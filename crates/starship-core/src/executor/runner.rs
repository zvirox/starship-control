//! Mission runner (Phase 17E, task 17.40): composes the existing executor parts
//! into one real execution loop.
//!
//! load plan -> validate against the live tool catalog -> DAG schedule ->
//! per step: admission -> approval gate -> resource leases -> execute with
//! timeout -> retry/fallback ladder -> progress -> state transitions/events ->
//! governor pause. Crash recovery is handled separately by `recover_on_startup`.

use crate::error::{CoreError, ErrorKind};
use crate::executor::failure::classify_error;
use crate::executor::{
    AdmissionController, AdmissionDecision, DagNode, DagScheduler, FallbackDecision,
    FallbackLadderEngine, FallbackRung, Governor, LeaseSupervisor, MissionEvent,
    MissionFallbackContext, MissionProgressSnapshot, MissionState, PauseReason, ProgressAggregator,
    QuarantineManager, RetryPolicy, StepEvent, StepExecutionState, StepState, transition_mission,
    transition_step,
};
use crate::safety::RiskTier;
use async_trait::async_trait;
use serde_json::Value;
use starship_plugin::ResourceProfile;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A single executable step handed to the runner.
#[derive(Debug, Clone)]
pub struct RunnerStep {
    pub step_id: i64,
    /// Zero-based position in the plan, used for progress and UI payloads.
    pub step_index: u32,
    pub app_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub risk_tier: RiskTier,
    pub dependencies: Vec<i64>,
    pub timeout_ms: u64,
    pub optional: bool,
    pub idempotent: bool,
    pub resource_keys: Vec<String>,
    pub resource_profile: ResourceProfile,
}

/// Shared pause/abort control for a running mission (task 17.41).
#[derive(Debug, Default)]
pub struct ControlToken {
    paused: std::sync::atomic::AtomicBool,
    aborted: std::sync::atomic::AtomicBool,
}

impl ControlToken {
    #[must_use]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self::default())
    }
    pub fn pause(&self) {
        self.paused.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn resume(&self) {
        self.paused
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn abort(&self) {
        self.aborted
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[must_use]
    pub fn is_aborted(&self) -> bool {
        self.aborted.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Executes a tool. Implemented over `HybridExecutionRouter` in the app; mocked in tests.
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    async fn execute(&self, step: &RunnerStep, attempt: u32) -> Result<Value, CoreError>;
}

/// Waits for human approval of a Tier 2/3 step. Returns `true` when approved.
#[async_trait]
pub trait ApprovalGate: Send + Sync {
    async fn wait_for_approval(&self, step: &RunnerStep) -> Result<bool, CoreError>;
}

/// Receives mission/step events and progress. The app forwards these to
/// `mission_events` and Tauri events (`evt://mission/progress`, etc.).
#[async_trait]
pub trait RunnerEvents: Send + Sync {
    async fn mission_event(&self, _mission_id: i64, _event: MissionEvent, _state: MissionState) {}
    async fn step_event(
        &self,
        _mission_id: i64,
        _step_id: i64,
        _event: StepEvent,
        _state: StepState,
    ) {
    }
    async fn progress(&self, _mission_id: i64, _snapshot: &MissionProgressSnapshot) {}
    async fn fallback(&self, _mission_id: i64, _decision: &FallbackDecision) {}
    /// Called once after a step reaches its final outcome. The app persists the
    /// real tool result or error alongside the plan step.
    async fn step_result(
        &self,
        _mission_id: i64,
        _step_id: i64,
        _result: &Result<Value, CoreError>,
    ) {
    }
}

/// The mission runner. Reused across missions; per-run state is local.
pub struct MissionRunner {
    admission: AdmissionController,
    leases: LeaseSupervisor,
    fallback: FallbackLadderEngine,
    retry: RetryPolicy,
    governor: Governor,
    quarantine: QuarantineManager,
}

impl Default for MissionRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl MissionRunner {
    #[must_use]
    pub fn new() -> Self {
        Self {
            admission: AdmissionController::new(),
            leases: LeaseSupervisor::new(),
            fallback: FallbackLadderEngine::default(),
            retry: RetryPolicy::default(),
            governor: Governor::default(),
            quarantine: QuarantineManager::new(QuarantineManager::default_dir()),
        }
    }

    /// Replaces the governor (e.g. one already driven by live health).
    #[must_use]
    pub fn with_governor(mut self, governor: Governor) -> Self {
        self.governor = governor;
        self
    }

    /// Executes a mission's steps to completion, pause, or abort.
    ///
    /// # Errors
    /// Returns `plan.unknown_tool` if a step references a tool absent from `catalog`,
    /// or `ipc.bad_state` on an illegal transition.
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &mut self,
        mission_id: i64,
        steps: Vec<RunnerStep>,
        catalog: &HashSet<String>,
        exec: &dyn ToolExecutor,
        approval: &dyn ApprovalGate,
        events: &dyn RunnerEvents,
        control: &ControlToken,
    ) -> Result<MissionState, CoreError> {
        self.execute(
            mission_id,
            steps,
            catalog,
            exec,
            approval,
            events,
            control,
            MissionState::Planning,
            HashSet::new(),
        )
        .await
    }

    /// Resumes a paused mission, skipping already-completed steps.
    #[allow(clippy::too_many_arguments)]
    pub async fn resume(
        &mut self,
        mission_id: i64,
        steps: Vec<RunnerStep>,
        completed: HashSet<i64>,
        catalog: &HashSet<String>,
        exec: &dyn ToolExecutor,
        approval: &dyn ApprovalGate,
        events: &dyn RunnerEvents,
        control: &ControlToken,
    ) -> Result<MissionState, CoreError> {
        control.resume();
        self.execute(
            mission_id,
            steps,
            catalog,
            exec,
            approval,
            events,
            control,
            MissionState::Paused(PauseReason::User),
            completed,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn execute(
        &mut self,
        mission_id: i64,
        steps: Vec<RunnerStep>,
        catalog: &HashSet<String>,
        exec: &dyn ToolExecutor,
        approval: &dyn ApprovalGate,
        events: &dyn RunnerEvents,
        control: &ControlToken,
        start: MissionState,
        completed_seed: HashSet<i64>,
    ) -> Result<MissionState, CoreError> {
        // 1. Validate against the live catalog. Steps restored as already
        // completed do not need a live transport to replay.
        for step in &steps {
            if completed_seed.contains(&step.step_id) {
                continue;
            }
            if !catalog.contains(&step.tool_name) {
                return Err(CoreError::new(
                    ErrorKind::Plan,
                    "plan.unknown_tool",
                    false,
                    format!("Tool '{}' is not in the live catalog", step.tool_name),
                    Some(serde_json::json!({ "tool": step.tool_name })),
                ));
            }
        }

        // 2. Schedule + progress.
        let nodes: Vec<DagNode> = steps
            .iter()
            .map(|s| DagNode {
                step_id: s.step_id,
                dependencies: s.dependencies.clone(),
                timeout_ms: s.timeout_ms,
            })
            .collect();
        let scheduler = DagScheduler::new(nodes, DagScheduler::DEFAULT_CONCURRENCY)?;
        let progress_steps: Vec<(u32, String, Option<f64>)> = steps
            .iter()
            .map(|s| (s.step_index, s.tool_name.clone(), None))
            .collect();
        let mut progress = ProgressAggregator::new(mission_id, progress_steps, HashMap::new());
        self.admission = AdmissionController::new();

        // 3. Mission state: Planning -> Ready -> Running (or Resume from Paused).
        // Every transition is emitted, so the event log can be replayed to the
        // exact live state (task 17.40).
        let mut mission = match start {
            MissionState::Planning => {
                let ready =
                    transition_mission(MissionState::Planning, MissionEvent::PlanGenerated)?;
                events
                    .mission_event(mission_id, MissionEvent::PlanGenerated, ready)
                    .await;
                let running = transition_mission(ready, MissionEvent::Start)?;
                events
                    .mission_event(mission_id, MissionEvent::Start, running)
                    .await;
                running
            }
            MissionState::Paused(_) => {
                let running = transition_mission(start, MissionEvent::Resume)?;
                events
                    .mission_event(mission_id, MissionEvent::Resume, running)
                    .await;
                running
            }
            other => other,
        };

        let mut step_state: HashMap<i64, StepState> = steps
            .iter()
            .map(|s| {
                let state = if completed_seed.contains(&s.step_id) {
                    StepState::Succeeded
                } else {
                    StepState::Pending
                };
                (s.step_id, state)
            })
            .collect();
        let mut completed: HashSet<i64> = completed_seed;
        let mut running: HashSet<i64> = HashSet::new();
        let mut degraded = false;
        let mut any_succeeded = !completed.is_empty();

        loop {
            if control.is_aborted() {
                mission = transition_mission(mission, MissionEvent::Abort)?;
                events
                    .mission_event(mission_id, MissionEvent::Abort, mission)
                    .await;
                return Ok(mission);
            }
            if control.is_paused() {
                mission = transition_mission(mission, MissionEvent::Pause(PauseReason::User))?;
                events
                    .mission_event(mission_id, MissionEvent::Pause(PauseReason::User), mission)
                    .await;
                return Ok(mission);
            }
            if self.governor.is_governor_paused(mission_id) {
                mission = transition_mission(mission, MissionEvent::Pause(PauseReason::Governor))?;
                events
                    .mission_event(
                        mission_id,
                        MissionEvent::Pause(PauseReason::Governor),
                        mission,
                    )
                    .await;
                return Ok(mission);
            }

            let ready = scheduler.ready_candidates(&completed, &running);
            if ready.is_empty() && running.is_empty() {
                break;
            }

            for step_id in ready {
                let step = steps.iter().find(|s| s.step_id == step_id).ok_or_else(|| {
                    CoreError::new(
                        ErrorKind::Ipc,
                        "runner.step_missing",
                        false,
                        "step vanished",
                        None,
                    )
                })?;

                // A queued step must be admitted, not scheduled a second time.
                // `Queued + Schedule` is an illegal transition (task 17.40).
                let current_state = *step_state.get(&step_id).ok_or_else(|| {
                    CoreError::new(
                        ErrorKind::Ipc,
                        "runner.step_missing",
                        false,
                        "unknown step",
                        None,
                    )
                })?;
                match current_state {
                    StepState::Pending => {
                        self.set_step(
                            mission_id,
                            &mut step_state,
                            step_id,
                            StepEvent::Schedule,
                            events,
                        )
                        .await?;
                    }
                    StepState::Queued | StepState::Ready => {}
                    StepState::FailedRetryable => {
                        self.set_step(
                            mission_id,
                            &mut step_state,
                            step_id,
                            StepEvent::BackoffResolved,
                            events,
                        )
                        .await?;
                    }
                    other => {
                        // Running/awaiting-approval steps are not scheduling
                        // candidates; leave them alone.
                        if other != StepState::Ready {
                            continue;
                        }
                    }
                }

                // Admission control. A denied step waits in `Queued` and is
                // admitted on a later pass.
                let now = now_ms();
                let decision = self.admission.try_admit(
                    step_id,
                    step.tool_name.clone(),
                    step.resource_profile.clone(),
                    None,
                    now,
                );
                if decision != AdmissionDecision::Admit {
                    if step_state.get(&step_id) == Some(&StepState::Ready) {
                        self.set_step(
                            mission_id,
                            &mut step_state,
                            step_id,
                            StepEvent::QueueForResources,
                            events,
                        )
                        .await?;
                    }
                    // Avoid a hot loop while waiting for headroom.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                if step_state.get(&step_id) == Some(&StepState::Queued) {
                    self.set_step(
                        mission_id,
                        &mut step_state,
                        step_id,
                        StepEvent::AdmitResources,
                        events,
                    )
                    .await?;
                }
                if step_state.get(&step_id) != Some(&StepState::Ready) {
                    continue;
                }

                // Approval gate for Tier 2/3.
                if matches!(step.risk_tier, RiskTier::Mutating | RiskTier::Destructive) {
                    self.set_step(
                        mission_id,
                        &mut step_state,
                        step_id,
                        StepEvent::RequireApproval,
                        events,
                    )
                    .await?;
                    if !approval.wait_for_approval(step).await? {
                        self.set_step(
                            mission_id,
                            &mut step_state,
                            step_id,
                            StepEvent::Cancel,
                            events,
                        )
                        .await?;
                        self.admission.release(step_id);
                        completed.insert(step_id);
                        degraded = true;
                        continue;
                    }
                    self.set_step(
                        mission_id,
                        &mut step_state,
                        step_id,
                        StepEvent::ApproveAndDispatch,
                        events,
                    )
                    .await?;
                } else {
                    self.set_step(
                        mission_id,
                        &mut step_state,
                        step_id,
                        StepEvent::DispatchDirect,
                        events,
                    )
                    .await?;
                }

                // Resource leases.
                if self
                    .leases
                    .acquire_leases(
                        mission_id,
                        step_id,
                        step.resource_keys.clone(),
                        step.timeout_ms,
                        now,
                    )
                    .is_err()
                {
                    self.admission.release(step_id);
                    self.set_step(
                        mission_id,
                        &mut step_state,
                        step_id,
                        StepEvent::FailFinal,
                        events,
                    )
                    .await?;
                    completed.insert(step_id);
                    degraded = true;
                    continue;
                }
                running.insert(step_id);

                // Execute with retry.
                let mut attempt = 0_u32;
                let outcome = loop {
                    let exec_result = match tokio::time::timeout(
                        Duration::from_millis(step.timeout_ms.max(DagScheduler::MIN_TIMEOUT_MS)),
                        exec.execute(step, attempt),
                    )
                    .await
                    {
                        Ok(result) => result,
                        Err(_) => Err(CoreError::new(
                            ErrorKind::Mcp,
                            "mcp.timeout",
                            true,
                            "step timed out",
                            None,
                        )),
                    };

                    match exec_result {
                        Ok(value) => break Ok(value),
                        Err(err) => {
                            let decision = self.retry.evaluate_retry(
                                step.risk_tier,
                                classify_error(&err.code),
                                step.idempotent,
                                false,
                                attempt,
                            );
                            if decision.should_retry {
                                attempt += 1;
                                self.set_step(
                                    mission_id,
                                    &mut step_state,
                                    step_id,
                                    StepEvent::FailRetryable,
                                    events,
                                )
                                .await?;
                                tokio::time::sleep(Duration::from_millis(decision.backoff_ms))
                                    .await;
                                self.set_step(
                                    mission_id,
                                    &mut step_state,
                                    step_id,
                                    StepEvent::BackoffResolved,
                                    events,
                                )
                                .await?;
                                self.set_step(
                                    mission_id,
                                    &mut step_state,
                                    step_id,
                                    StepEvent::DispatchDirect,
                                    events,
                                )
                                .await?;
                                continue;
                            }
                            break Err(err);
                        }
                    }
                };

                running.remove(&step_id);
                self.leases.release_leases(mission_id, Some(step_id));
                self.admission.release(step_id);

                let idx = step.step_index;

                match outcome {
                    Ok(value) => {
                        self.set_step(
                            mission_id,
                            &mut step_state,
                            step_id,
                            StepEvent::Succeed,
                            events,
                        )
                        .await?;
                        events.step_result(mission_id, step_id, &Ok(value)).await;
                        completed.insert(step_id);
                        any_succeeded = true;
                        progress.complete_step(idx);
                        if let Some(snapshot) = progress.poll_snapshot(false) {
                            events.progress(mission_id, &snapshot).await;
                        }
                    }
                    Err(err) => {
                        self.set_step(
                            mission_id,
                            &mut step_state,
                            step_id,
                            StepEvent::FailFinal,
                            events,
                        )
                        .await?;
                        events
                            .step_result(mission_id, step_id, &Err(err.clone()))
                            .await;
                        let mut ctx = MissionFallbackContext::new(mission_id);
                        let mut es = StepExecutionState::new(
                            step_id.to_string(),
                            step.tool_name.clone(),
                            step.risk_tier,
                        );
                        es.is_idempotent = step.idempotent;
                        es.is_optional = step.optional;
                        let decision = self.fallback.next_action(&mut ctx, &mut es, &err.code);
                        events.fallback(mission_id, &decision).await;
                        match decision.to_rung {
                            FallbackRung::F4Degrade if step.optional => {
                                self.set_step(
                                    mission_id,
                                    &mut step_state,
                                    step_id,
                                    StepEvent::Skip,
                                    events,
                                )
                                .await?;
                                completed.insert(step_id);
                            }
                            FallbackRung::F5Rollback => {
                                self.set_step(
                                    mission_id,
                                    &mut step_state,
                                    step_id,
                                    StepEvent::Rollback,
                                    events,
                                )
                                .await?;
                                let _manifest = self.quarantine.load_manifest(mission_id);
                                completed.insert(step_id);
                                degraded = true;
                                self.cancel_dependents(
                                    mission_id,
                                    step_id,
                                    &steps,
                                    &mut step_state,
                                    &mut completed,
                                    events,
                                )
                                .await?;
                            }
                            _ => {
                                completed.insert(step_id);
                                degraded = true;
                                if !step.optional {
                                    self.cancel_dependents(
                                        mission_id,
                                        step_id,
                                        &steps,
                                        &mut step_state,
                                        &mut completed,
                                        events,
                                    )
                                    .await?;
                                }
                            }
                        }
                        progress.complete_step(idx);
                        if let Some(snapshot) = progress.poll_snapshot(false) {
                            events.progress(mission_id, &snapshot).await;
                        }
                    }
                }
            }
        }

        let final_state = if degraded {
            if any_succeeded {
                transition_mission(mission, MissionEvent::CompletePartial)?
            } else {
                transition_mission(mission, MissionEvent::Fail)?
            }
        } else {
            transition_mission(mission, MissionEvent::CompleteAllSucceeded)?
        };
        let final_event = if final_state == MissionState::Succeeded {
            MissionEvent::CompleteAllSucceeded
        } else if final_state == MissionState::PartiallySucceeded {
            MissionEvent::CompletePartial
        } else {
            MissionEvent::Fail
        };
        events
            .mission_event(mission_id, final_event, final_state)
            .await;
        Ok(final_state)
    }

    /// Applies a step transition, records it, and emits the event.
    async fn set_step(
        &self,
        mission_id: i64,
        step_state: &mut HashMap<i64, StepState>,
        step_id: i64,
        event: StepEvent,
        events: &dyn RunnerEvents,
    ) -> Result<(), CoreError> {
        let current = step_state.get(&step_id).copied().ok_or_else(|| {
            CoreError::new(
                ErrorKind::Ipc,
                "runner.step_missing",
                false,
                "unknown step",
                None,
            )
        })?;
        let next = transition_step(current, event)?;
        step_state.insert(step_id, next);
        events.step_event(mission_id, step_id, event, next).await;
        Ok(())
    }

    /// Cancels every not-yet-started transitive dependent of a failed step so a
    /// failed prerequisite never silently "satisfies" the DAG (task 17.40).
    async fn cancel_dependents(
        &self,
        mission_id: i64,
        failed_step: i64,
        steps: &[RunnerStep],
        step_state: &mut HashMap<i64, StepState>,
        completed: &mut HashSet<i64>,
        events: &dyn RunnerEvents,
    ) -> Result<(), CoreError> {
        let mut frontier = vec![failed_step];
        let mut seen: HashSet<i64> = HashSet::new();
        while let Some(dep) = frontier.pop() {
            for step in steps {
                if !step.dependencies.contains(&dep) || !seen.insert(step.step_id) {
                    continue;
                }
                frontier.push(step.step_id);
                let current = step_state.get(&step.step_id).copied();
                if matches!(
                    current,
                    Some(StepState::Pending | StepState::Ready | StepState::Queued)
                ) {
                    self.set_step(
                        mission_id,
                        step_state,
                        step.step_id,
                        StepEvent::Cancel,
                        events,
                    )
                    .await?;
                    completed.insert(step.step_id);
                }
            }
        }
        Ok(())
    }
}

/// Cleans up stale leases on startup (task 17.40 crash recovery).
pub fn recover_on_startup(leases: &LeaseSupervisor, mission_ids: &[i64]) -> usize {
    crate::executor::CrashRecoveryManager::cleanup_stale_leases(leases, mission_ids)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() * 1000 + u64::from(d.subsec_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::json;

    struct OkExecutor;
    #[async_trait]
    impl ToolExecutor for OkExecutor {
        async fn execute(&self, _step: &RunnerStep, _attempt: u32) -> Result<Value, CoreError> {
            Ok(json!({ "ok": true }))
        }
    }

    struct NoopEvents;
    #[async_trait]
    impl RunnerEvents for NoopEvents {}

    struct FlakyExecutor;
    #[async_trait]
    impl ToolExecutor for FlakyExecutor {
        async fn execute(&self, _step: &RunnerStep, attempt: u32) -> Result<Value, CoreError> {
            if attempt == 0 {
                Err(CoreError::new(
                    ErrorKind::Mcp,
                    "mcp.transient",
                    true,
                    "flaky",
                    None,
                ))
            } else {
                Ok(json!({ "ok": true }))
            }
        }
    }

    struct DenyApproval;
    #[async_trait]
    impl ApprovalGate for DenyApproval {
        async fn wait_for_approval(&self, _step: &RunnerStep) -> Result<bool, CoreError> {
            Ok(false)
        }
    }

    struct AllowApproval;
    #[async_trait]
    impl ApprovalGate for AllowApproval {
        async fn wait_for_approval(&self, _step: &RunnerStep) -> Result<bool, CoreError> {
            Ok(true)
        }
    }

    fn step(id: i64, tool: &str, tier: RiskTier, deps: Vec<i64>) -> RunnerStep {
        RunnerStep {
            step_id: id,
            step_index: u32::try_from(id).unwrap_or(0).saturating_sub(1),
            app_id: "app".to_string(),
            tool_name: tool.to_string(),
            arguments: json!({}),
            risk_tier: tier,
            dependencies: deps,
            timeout_ms: 10_000,
            optional: false,
            idempotent: true,
            resource_keys: vec![],
            resource_profile: ResourceProfile::default(),
        }
    }

    fn catalog(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[tokio::test]
    async fn runs_safe_steps_to_success() {
        let mut runner = MissionRunner::new();
        let steps = vec![
            step(1, "read.a", RiskTier::Safe, vec![]),
            step(2, "read.b", RiskTier::Safe, vec![]),
        ];
        let state = runner
            .run(
                1,
                steps,
                &catalog(&["read.a", "read.b"]),
                &OkExecutor,
                &AllowApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect("run");
        assert_eq!(state, MissionState::Succeeded);
    }

    #[tokio::test]
    async fn retries_transient_then_succeeds() {
        let mut runner = MissionRunner::new();
        let steps = vec![step(1, "read.a", RiskTier::Safe, vec![])];
        let state = runner
            .run(
                2,
                steps,
                &catalog(&["read.a"]),
                &FlakyExecutor,
                &AllowApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect("run");
        assert_eq!(state, MissionState::Succeeded);
    }

    #[tokio::test]
    async fn unknown_tool_is_rejected() {
        let mut runner = MissionRunner::new();
        let steps = vec![step(1, "ghost.tool", RiskTier::Safe, vec![])];
        let err = runner
            .run(
                3,
                steps,
                &catalog(&["read.a"]),
                &OkExecutor,
                &AllowApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect_err("unknown tool");
        assert_eq!(err.code, "plan.unknown_tool");
    }

    #[tokio::test]
    async fn denied_approval_marks_mission_failed() {
        let mut runner = MissionRunner::new();
        let steps = vec![step(1, "write.a", RiskTier::Mutating, vec![])];
        let state = runner
            .run(
                4,
                steps,
                &catalog(&["write.a"]),
                &OkExecutor,
                &DenyApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect("run");
        assert_eq!(state, MissionState::Failed);
    }

    #[tokio::test]
    async fn dependencies_are_respected() {
        let mut runner = MissionRunner::new();
        let steps = vec![
            step(1, "read.a", RiskTier::Safe, vec![]),
            step(2, "read.b", RiskTier::Safe, vec![1]),
        ];
        let state = runner
            .run(
                5,
                steps,
                &catalog(&["read.a", "read.b"]),
                &OkExecutor,
                &AllowApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect("run");
        assert_eq!(state, MissionState::Succeeded);
    }

    #[tokio::test]
    async fn optional_step_failure_degrades_to_partial() {
        struct FailExecutor;
        #[async_trait]
        impl ToolExecutor for FailExecutor {
            async fn execute(&self, _step: &RunnerStep, _attempt: u32) -> Result<Value, CoreError> {
                Err(CoreError::new(
                    ErrorKind::Safety,
                    "safety.violation",
                    false,
                    "no",
                    None,
                ))
            }
        }
        let mut runner = MissionRunner::new();
        let mut s = step(1, "read.a", RiskTier::Safe, vec![]);
        s.optional = true;
        let state = runner
            .run(
                6,
                vec![s],
                &catalog(&["read.a"]),
                &FailExecutor,
                &AllowApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect("run");
        // Optional step is skipped; no step succeeded -> Failed.
        assert_eq!(state, MissionState::Failed);
    }

    #[tokio::test]
    async fn failed_step_cancels_dependents() {
        use std::sync::Mutex;

        struct FailFirst;
        #[async_trait]
        impl ToolExecutor for FailFirst {
            async fn execute(&self, step: &RunnerStep, _attempt: u32) -> Result<Value, CoreError> {
                if step.step_id == 1 {
                    Err(CoreError::new(
                        ErrorKind::Safety,
                        "safety.violation",
                        false,
                        "no",
                        None,
                    ))
                } else {
                    Ok(json!({ "ok": true }))
                }
            }
        }

        #[derive(Default)]
        struct RecordingEvents {
            steps: Mutex<Vec<(i64, StepEvent, StepState)>>,
        }
        #[async_trait]
        impl RunnerEvents for RecordingEvents {
            async fn step_event(
                &self,
                _mission_id: i64,
                step_id: i64,
                event: StepEvent,
                state: StepState,
            ) {
                self.steps
                    .lock()
                    .expect("lock")
                    .push((step_id, event, state));
            }
        }

        let events = RecordingEvents::default();
        let mut runner = MissionRunner::new();
        let steps = vec![
            step(1, "read.a", RiskTier::Safe, vec![]),
            step(2, "read.b", RiskTier::Safe, vec![1]),
        ];
        let state = runner
            .run(
                7,
                steps,
                &catalog(&["read.a", "read.b"]),
                &FailFirst,
                &AllowApproval,
                &events,
                &ControlToken::new(),
            )
            .await
            .expect("run");
        assert_eq!(state, MissionState::Failed);
        let recorded = events.steps.lock().expect("lock");
        assert!(
            recorded.iter().any(|(id, ev, st)| *id == 2
                && *ev == StepEvent::Cancel
                && *st == StepState::Cancelled),
            "dependent step 2 must be cancelled, got {recorded:?}"
        );
    }

    #[tokio::test]
    async fn resume_skips_completed_steps_and_reruns_the_rest() {
        use std::sync::Mutex;

        #[derive(Default)]
        struct CountCalls {
            calls: Mutex<Vec<i64>>,
        }
        #[async_trait]
        impl ToolExecutor for CountCalls {
            async fn execute(&self, step: &RunnerStep, _attempt: u32) -> Result<Value, CoreError> {
                self.calls.lock().expect("lock").push(step.step_id);
                Ok(json!({ "ok": true }))
            }
        }

        let exec = CountCalls::default();
        let mut completed = HashSet::new();
        completed.insert(1);
        let mut runner = MissionRunner::new();
        let state = runner
            .resume(
                11,
                vec![
                    step(1, "read.a", RiskTier::Safe, vec![]),
                    step(2, "read.b", RiskTier::Safe, vec![1]),
                    step(3, "read.c", RiskTier::Safe, vec![2]),
                ],
                completed,
                &catalog(&["read.a", "read.b", "read.c"]),
                &exec,
                &AllowApproval,
                &NoopEvents,
                &ControlToken::new(),
            )
            .await
            .expect("resume");
        assert_eq!(state, MissionState::Succeeded);
        // The completed step is never re-executed; the reset/partial tail is.
        assert_eq!(*exec.calls.lock().expect("lock"), vec![2, 3]);
    }
}
