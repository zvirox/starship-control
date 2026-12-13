//! Mission control IPC (Phase 17E, task 17.41): wires the `MissionRunner` to the
//! app — a router-backed executor, a DB-backed approval gate, and an event sink
//! that persists to `mission_events` and emits Tauri events — plus
//! `run`/`pause`/`resume`/`abort`/`restart_step` commands.

use crate::engine_log::{EngineLog, record_and_emit, redact};
use async_trait::async_trait;
use serde_json::json;
use starship_core::executor::{
    ApprovalGate, ControlToken, FallbackDecision, MissionEvent, MissionProgressSnapshot,
    MissionRunner, MissionState, RunnerEvents, RunnerStep, StepEvent, StepState, ToolExecutor,
};
use starship_core::planner::TaskSheet;
use starship_core::safety::{RiskTier, SecretScrubber};
use starship_db::{Database, NewMissionEvent, PlanRecord, PlanStepRecord};
use starship_mcp::{HybridExecutionRouter, ToolAggregator};
use starship_plugin::ResourceProfile;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

/// Executes tools through the real `HybridExecutionRouter` (socket / stdio).
pub struct RouterExecutor {
    router: HybridExecutionRouter,
    app: AppHandle,
    log: EngineLog,
}

impl RouterExecutor {
    #[must_use]
    pub fn new(db: Database, app: AppHandle, log: EngineLog) -> Self {
        Self {
            router: HybridExecutionRouter::new(db),
            app,
            log,
        }
    }
}

#[async_trait]
impl ToolExecutor for RouterExecutor {
    async fn execute(
        &self,
        step: &RunnerStep,
        _attempt: u32,
    ) -> Result<serde_json::Value, starship_core::CoreError> {
        let arguments = step.arguments.to_string();
        record_and_emit(
            &self.app,
            &self.log,
            "router",
            "tool_call",
            format!("{} → {}", step.app_id, step.tool_name),
            Some(redact(&SecretScrubber::scrub(&arguments, &[]))),
        );
        let result = self
            .router
            .route_and_call(
                &step.app_id,
                &step.tool_name,
                step.arguments.clone(),
                step.timeout_ms,
            )
            .await;
        let (kind, message, detail) = match &result {
            Ok(value) => (
                "tool_result",
                format!("{} · ok", step.tool_name),
                Some(redact(&value.to_string())),
            ),
            Err(err) => (
                "tool_error",
                format!("{} · {}", step.tool_name, err.code),
                Some(err.user_message.clone()),
            ),
        };
        record_and_emit(&self.app, &self.log, "router", kind, message, detail);
        result
    }
}

/// Waits for the human approval recorded on the plan step (argument-bound).
pub struct DbApprovalGate {
    db: Database,
    poll: Duration,
    timeout: Duration,
}

impl DbApprovalGate {
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self {
            db,
            poll: Duration::from_millis(500),
            timeout: Duration::from_secs(300),
        }
    }
}

#[async_trait]
impl ApprovalGate for DbApprovalGate {
    async fn wait_for_approval(&self, step: &RunnerStep) -> Result<bool, starship_core::CoreError> {
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            if let Some(record) = self.db.get_plan_step(step.step_id)? {
                match record.approval_status.as_str() {
                    "approved" => return Ok(true),
                    "rejected" => return Ok(false),
                    _ => {}
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(self.poll).await;
        }
    }
}

/// Canonical UI string for a step state (`StepStatePayload.state`).
fn ui_step_state(state: StepState) -> &'static str {
    match state {
        StepState::Pending | StepState::Ready => "pending",
        StepState::Queued => "queued",
        StepState::AwaitingApproval => "paused_approval",
        StepState::Running | StepState::FailedRetryable => "running",
        StepState::Succeeded => "success",
        StepState::FailedFinal | StepState::Interrupted => "failed",
        StepState::Skipped | StepState::Cancelled => "skipped",
        StepState::RolledBack => "rolled_back",
    }
}

/// Canonical UI string for a mission state.
fn ui_mission_state(state: MissionState) -> &'static str {
    match state {
        MissionState::Planning => "planning",
        MissionState::Ready => "ready",
        MissionState::Running => "running",
        MissionState::Paused(_) => "paused",
        MissionState::Succeeded => "succeeded",
        MissionState::PartiallySucceeded => "partially_succeeded",
        MissionState::Failed => "failed",
        MissionState::Aborted => "aborted",
    }
}

/// Maps a mission state onto the `missions.status` CHECK constraint.
fn db_mission_status(state: MissionState) -> &'static str {
    match state {
        MissionState::Planning | MissionState::Ready | MissionState::Running => "active",
        MissionState::Paused(_) => "paused",
        MissionState::Succeeded | MissionState::PartiallySucceeded => "completed",
        MissionState::Failed => "failed",
        MissionState::Aborted => "aborted",
    }
}

/// Persists every transition to `mission_events` and emits Tauri events.
///
/// The persisted payload is exactly the serialized `MissionEvent`/`StepEvent`
/// (unit variants as JSON strings), which is what
/// `Database::rebuild_mission_state()` replays. The Tauri payload is the
/// camelCase UI contract, which is deliberately a different shape.
pub struct TauriEvents {
    app: AppHandle,
    db: Database,
    log: EngineLog,
}

impl TauriEvents {
    #[must_use]
    pub fn new(app: AppHandle, db: Database, log: EngineLog) -> Self {
        Self { app, db, log }
    }

    fn record(
        &self,
        mission_id: i64,
        step_id: Option<i64>,
        kind: &str,
        payload: &serde_json::Value,
    ) {
        let event = NewMissionEvent {
            mission_id,
            step_id,
            ts_ms: now_ms(),
            kind: kind.to_string(),
            payload_json: payload.to_string(),
        };
        let _ = self.db.record_mission_event(&event);
    }
}

#[async_trait]
impl RunnerEvents for TauriEvents {
    async fn mission_event(&self, mission_id: i64, event: MissionEvent, state: MissionState) {
        let payload = serde_json::to_value(event).unwrap_or(serde_json::Value::Null);
        self.record(mission_id, None, "mission_transition", &payload);
        record_and_emit(
            &self.app,
            &self.log,
            "mission",
            "transition",
            format!("mission {mission_id} · {}", event_name(event)),
            Some(format!("state={}", ui_mission_state(state))),
        );
        let _ = self
            .db
            .update_mission_status(mission_id, db_mission_status(state));
        let _ = self.app.emit(
            "evt://mission/state",
            json!({
                "missionId": mission_id,
                "state": ui_mission_state(state),
                "event": event_name(event),
            }),
        );
    }

    async fn step_event(&self, mission_id: i64, step_id: i64, event: StepEvent, state: StepState) {
        let payload = serde_json::to_value(event).unwrap_or(serde_json::Value::Null);
        self.record(mission_id, Some(step_id), "step_transition", &payload);
        record_and_emit(
            &self.app,
            &self.log,
            "mission",
            "step_transition",
            format!("mission {mission_id} · step {step_id} · {event:?}"),
            Some(format!("state={}", ui_step_state(state))),
        );

        // Mirror terminal/progress transitions onto the plan row so a reload
        // (or crash recovery) sees the truth without replaying the log.
        match state {
            StepState::Running => {
                let _ = self
                    .db
                    .update_step_execution(step_id, "running", None, None);
            }
            StepState::Succeeded => {
                let _ = self
                    .db
                    .update_step_execution(step_id, "success", None, None);
            }
            StepState::FailedFinal | StepState::RolledBack | StepState::Interrupted => {
                let _ = self.db.update_step_execution(step_id, "failed", None, None);
            }
            StepState::Skipped | StepState::Cancelled => {
                let _ = self
                    .db
                    .update_step_execution(step_id, "skipped", None, None);
            }
            _ => {}
        }

        let step_index = self
            .db
            .get_plan_step(step_id)
            .ok()
            .flatten()
            .map_or(0, |record| u32::try_from(record.step_index).unwrap_or(0));
        let _ = self.app.emit(
            "evt://step/state",
            json!({
                "missionId": mission_id,
                "stepId": step_id,
                "stepIndex": step_index,
                "state": ui_step_state(state),
                "failureClass": null,
                "error": null,
                "attempt": 0,
            }),
        );
    }

    async fn progress(&self, _mission_id: i64, snapshot: &MissionProgressSnapshot) {
        // The snapshot already serializes to `MissionProgressPayload`
        // (camelCase, numeric missionId, etaRange).
        let _ = self.app.emit("evt://mission/progress", snapshot);
    }

    async fn fallback(&self, mission_id: i64, decision: &FallbackDecision) {
        self.record(
            mission_id,
            None,
            "fallback",
            &json!({ "decision": format!("{:?}", decision.to_rung) }),
        );
        record_and_emit(
            &self.app,
            &self.log,
            "mission",
            "fallback",
            format!("mission {mission_id} · {:?}", decision.to_rung),
            decision.reason.clone().into(),
        );
        let _ = self.app.emit("evt://mission/fallback", decision);
    }

    async fn step_result(
        &self,
        _mission_id: i64,
        step_id: i64,
        result: &Result<serde_json::Value, starship_core::CoreError>,
    ) {
        match result {
            Ok(value) => {
                let _ = self.db.update_step_execution(
                    step_id,
                    "success",
                    Some(&value.to_string()),
                    None,
                );
            }
            Err(err) => {
                let message = format!("{}: {}", err.code, err.user_message);
                let _ = self
                    .db
                    .update_step_execution(step_id, "failed", None, Some(&message));
            }
        }
    }
}

fn event_name(event: MissionEvent) -> &'static str {
    match event {
        MissionEvent::PlanGenerated => "plan_generated",
        MissionEvent::Start => "start",
        MissionEvent::Pause(_) => "pause",
        MissionEvent::Resume => "resume",
        MissionEvent::CompleteAllSucceeded => "complete_all_succeeded",
        MissionEvent::CompletePartial => "complete_partial",
        MissionEvent::Fail => "fail",
        MissionEvent::Abort => "abort",
    }
}

/// Managed state: one runner plus per-mission control tokens.
#[derive(Default)]
pub struct MissionControl {
    runner: tokio::sync::Mutex<MissionRunner>,
    tokens: std::sync::Mutex<HashMap<i64, Arc<ControlToken>>>,
}

impl MissionControl {
    fn token(&self, mission_id: i64) -> Arc<ControlToken> {
        match self.tokens.lock() {
            Ok(mut map) => map
                .entry(mission_id)
                .or_insert_with(ControlToken::new)
                .clone(),
            Err(_) => ControlToken::new(),
        }
    }
}

/// Names of every tool in the curated catalog. The runner still validates each
/// step against the catalog it was started with, so an unknown tool fails
/// before any transport is touched.
fn live_catalog() -> HashSet<String> {
    let mut set: HashSet<String> = ToolAggregator::get_curated_ecosystem_tools()
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    for extra in [
        "ssp.capture.status",
        "starship.record_for",
        "starship.open_app",
        "eep.open_app",
        "ssp.open_app",
        "alp.open_app",
        "nwp.open_app",
        "atp.open_app",
    ] {
        set.insert(extra.to_string());
    }
    set
}

/// Builds runner steps from the persisted plan steps, restoring the DAG edges
/// declared in the task sheet (`depends_on`). The plan step row is the source of
/// truth for the step id; the task-sheet index is mapped onto it.
fn build_steps(plan: &PlanRecord, records: &[PlanStepRecord]) -> Vec<RunnerStep> {
    let tasksheet: Option<TaskSheet> = serde_json::from_str(&plan.raw_tasksheet_json).ok();
    let mut by_index: HashMap<i64, i64> = HashMap::new();
    for record in records {
        by_index.insert(record.step_index, record.id);
    }

    records
        .iter()
        .map(|record| {
            let dependencies = tasksheet
                .as_ref()
                .and_then(|sheet| {
                    sheet
                        .steps
                        .iter()
                        .find(|s| i64::from(s.step_index) == record.step_index)
                })
                .map_or_default(|step| {
                    step.depends_on
                        .iter()
                        .filter_map(|idx| by_index.get(&i64::from(*idx)).copied())
                        .collect::<Vec<i64>>()
                });
            let risk_tier = RiskTier::from_u8(u8::try_from(record.risk_tier).unwrap_or(1))
                .unwrap_or(RiskTier::Safe);
            RunnerStep {
                step_id: record.id,
                step_index: u32::try_from(record.step_index).unwrap_or(0),
                app_id: record.app_id.clone(),
                tool_name: record.tool_name.clone(),
                arguments: serde_json::from_str(&record.arguments_json)
                    .unwrap_or_else(|_| json!({})),
                risk_tier,
                dependencies,
                timeout_ms: 60_000,
                optional: false,
                // Read-only tools are safe to retry; mutating tools are not.
                idempotent: risk_tier == RiskTier::Safe,
                resource_keys: vec![],
                resource_profile: ResourceProfile::default(),
            }
        })
        .collect()
}

/// Steps already recorded as successful in the plan. This is authoritative for
/// resume, so restarting a step is a single plan-row update.
fn completed_steps(db: &Database, mission_id: i64) -> HashSet<i64> {
    db.get_active_plan(mission_id)
        .ok()
        .flatten()
        .map_or_default(|(_, steps)| {
            steps
                .into_iter()
                .filter(|step| step.execution_status == "success")
                .map(|step| step.id)
                .collect()
        })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

/// Loads the mission's plan and steps, failing loudly when no plan exists.
fn load_plan(
    db: &Database,
    mission_id: i64,
) -> Result<(Vec<RunnerStep>, HashSet<String>), starship_core::CoreError> {
    let (plan, records) = db.get_active_plan(mission_id)?.ok_or_else(|| {
        starship_core::CoreError::plan(
            "plan.not_found",
            false,
            format!("Mission {mission_id} has no active plan"),
            None,
        )
    })?;
    let steps = build_steps(&plan, &records);
    if steps.is_empty() {
        return Err(starship_core::CoreError::plan(
            "plan.empty",
            false,
            format!("Mission {mission_id} plan has no steps"),
            None,
        ));
    }
    Ok((steps, live_catalog()))
}

/// Starts (or resumes) a mission on the shared runner in the background.
fn spawn_run(
    app: AppHandle,
    db: Database,
    control: Arc<MissionControl>,
    log: EngineLog,
    mission_id: i64,
    resume: bool,
) -> Result<(), starship_core::CoreError> {
    let (steps, catalog) = load_plan(&db, mission_id)?;
    let completed = if resume {
        completed_steps(&db, mission_id)
    } else {
        HashSet::new()
    };
    let token = control.token(mission_id);
    let exec = RouterExecutor::new(db.clone(), app.clone(), log.clone());
    let approval = DbApprovalGate::new(db.clone());
    let events = TauriEvents::new(app, db, log);

    tauri::async_runtime::spawn(async move {
        let mut runner = control.runner.lock().await;
        let result = if resume {
            runner
                .resume(
                    mission_id, steps, completed, &catalog, &exec, &approval, &events, &token,
                )
                .await
        } else {
            runner
                .run(
                    mission_id, steps, &catalog, &exec, &approval, &events, &token,
                )
                .await
        };
        if let Err(err) = result {
            events
                .mission_event(mission_id, MissionEvent::Fail, MissionState::Failed)
                .await;
            tracing::error!(
                target: "starship_mission",
                mission_id,
                code = %err.code,
                "mission runner failed: {err}"
            );
        }
    });
    Ok(())
}

/// Loads the mission's plan and starts the runner in the background.
#[tauri::command]
pub async fn cmd_mission_run(
    app: AppHandle,
    db: State<'_, Database>,
    control: State<'_, Arc<MissionControl>>,
    log: State<'_, crate::engine_log::EngineLog>,
    mission_id: i64,
) -> Result<(), starship_core::CoreError> {
    crate::engine_log::record_and_emit(
        &app,
        &log,
        "ipc",
        "command",
        format!("cmd_mission_run mission_id={mission_id}"),
        None,
    );
    spawn_run(
        app,
        db.inner().clone(),
        control.inner().clone(),
        log.inner().clone(),
        mission_id,
        false,
    )
}

#[tauri::command]
pub async fn cmd_mission_pause(
    app: AppHandle,
    control: State<'_, Arc<MissionControl>>,
    log: State<'_, EngineLog>,
    mission_id: i64,
) -> Result<(), starship_core::CoreError> {
    record_and_emit(
        &app,
        &log,
        "ipc",
        "command",
        format!("cmd_mission_pause mission_id={mission_id}"),
        None,
    );
    control.token(mission_id).pause();
    Ok(())
}

#[tauri::command]
pub async fn cmd_mission_resume(
    app: AppHandle,
    db: State<'_, Database>,
    control: State<'_, Arc<MissionControl>>,
    log: State<'_, EngineLog>,
    mission_id: i64,
) -> Result<(), starship_core::CoreError> {
    record_and_emit(
        &app,
        &log,
        "ipc",
        "command",
        format!("cmd_mission_resume mission_id={mission_id}"),
        None,
    );
    spawn_run(
        app,
        db.inner().clone(),
        control.inner().clone(),
        log.inner().clone(),
        mission_id,
        true,
    )
}

#[tauri::command]
pub async fn cmd_mission_abort(
    app: AppHandle,
    control: State<'_, Arc<MissionControl>>,
    log: State<'_, EngineLog>,
    mission_id: i64,
) -> Result<(), starship_core::CoreError> {
    record_and_emit(
        &app,
        &log,
        "ipc",
        "command",
        format!("cmd_mission_abort mission_id={mission_id}"),
        None,
    );
    control.token(mission_id).abort();
    Ok(())
}

/// Clears a step back to `pending` and resumes the mission so the step is
/// re-scheduled for real (task 17.43 recovery flow).
#[tauri::command]
pub async fn cmd_mission_restart_step(
    app: AppHandle,
    db: State<'_, Database>,
    control: State<'_, Arc<MissionControl>>,
    log: State<'_, EngineLog>,
    mission_id: i64,
    step_id: i64,
) -> Result<(), starship_core::CoreError> {
    let record = db.get_plan_step(step_id)?.ok_or_else(|| {
        starship_core::CoreError::plan(
            "plan.step_not_found",
            false,
            format!("Plan step {step_id} does not exist"),
            None,
        )
    })?;
    let plan = db.get_active_plan(mission_id)?.ok_or_else(|| {
        starship_core::CoreError::plan(
            "plan.not_found",
            false,
            format!("Mission {mission_id} has no active plan"),
            None,
        )
    })?;
    if record.plan_id != plan.0.id {
        return Err(starship_core::CoreError::plan(
            "plan.step_mismatch",
            false,
            format!("Step {step_id} does not belong to mission {mission_id}"),
            None,
        ));
    }
    record_and_emit(
        &app,
        &log,
        "ipc",
        "command",
        format!("cmd_mission_restart_step mission_id={mission_id} step_id={step_id}"),
        None,
    );
    db.update_step_execution(step_id, "pending", None, None)?;
    spawn_run(
        app,
        db.inner().clone(),
        control.inner().clone(),
        log.inner().clone(),
        mission_id,
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_non_empty() {
        assert!(!live_catalog().is_empty());
    }

    #[test]
    fn control_token_pause_abort() {
        let token = ControlToken::new();
        assert!(!token.is_paused());
        token.pause();
        assert!(token.is_paused());
        token.resume();
        assert!(!token.is_paused());
        token.abort();
        assert!(token.is_aborted());
    }

    #[test]
    fn plan_step_states_map_to_the_ui_contract() {
        assert_eq!(ui_step_state(StepState::Succeeded), "success");
        assert_eq!(
            ui_step_state(StepState::AwaitingApproval),
            "paused_approval"
        );
        assert_eq!(ui_step_state(StepState::Cancelled), "skipped");
        assert_eq!(ui_mission_state(MissionState::Succeeded), "succeeded");
    }

    #[test]
    fn events_persist_in_the_replayable_schema() {
        // The DB replayer expects a JSON `MissionEvent`, not a Debug string.
        let payload = serde_json::to_string(&MissionEvent::PlanGenerated).expect("serialize");
        let parsed: MissionEvent = serde_json::from_str(&payload).expect("parse");
        assert_eq!(parsed, MissionEvent::PlanGenerated);
        let step_payload = serde_json::to_string(&StepEvent::Schedule).expect("serialize");
        let parsed_step: StepEvent = serde_json::from_str(&step_payload).expect("parse");
        assert_eq!(parsed_step, StepEvent::Schedule);
    }

    #[test]
    fn build_steps_restores_dag_edges_from_the_tasksheet() {
        let plan = PlanRecord {
            id: 10,
            mission_id: 1,
            version: 1,
            title: "t".to_string(),
            summary: "s".to_string(),
            raw_tasksheet_json: serde_json::json!({
                "version": 1,
                "goal": "g",
                "title": "t",
                "summary": "s",
                "steps": [
                    {"step_index": 0, "app_id": "eep", "tool_name": "a", "arguments": {}, "risk_tier": 1, "diff_summary": "d", "depends_on": []},
                    {"step_index": 1, "app_id": "eep", "tool_name": "b", "arguments": {}, "risk_tier": 1, "diff_summary": "d", "depends_on": [0]}
                ]
            })
            .to_string(),
            status: "executing".to_string(),
            approved_by: None,
            approved_at: None,
            created_at: "now".to_string(),
            updated_at: "now".to_string(),
            planner_mode: "template".to_string(),
            model_usable: false,
        };
        let records = vec![record(100, 0), record(101, 1)];
        let steps = build_steps(&plan, &records);
        assert_eq!(steps[0].dependencies, Vec::<i64>::new());
        assert_eq!(steps[1].dependencies, vec![100]);
        assert!(steps[0].idempotent);
    }

    fn record(id: i64, index: i64) -> PlanStepRecord {
        PlanStepRecord {
            id,
            plan_id: 10,
            step_index: index,
            app_id: "eep".to_string(),
            tool_name: "a".to_string(),
            arguments_json: "{}".to_string(),
            risk_tier: 1,
            approval_status: "auto".to_string(),
            execution_status: "pending".to_string(),
            diff_summary: Some("d".to_string()),
            result_json: None,
            error_message: None,
            started_at: None,
            finished_at: None,
        }
    }
}
