//! Chat uses a closed set of host actions and the intersection of trusted
//! schemas with tools advertised on existing sockets. Never probe executables.
use super::{
    AggregatedTool, CoreError, Database, Duration, RiskTier, SafetyArbiter, ToolAggregator,
    ToolCall, spawn_app,
};
use serde_json::{Value, json};
use starship_db::AppRecord;
use starship_mcp::{McpSession, UnixTransportClient, known_apps};
use starship_plugin::PluginTool;

const START: &str = "ssp.capture.start_recording";
const STOP: &str = "ssp.capture.stop_recording";
const RECORD: &str = "starship.record_for";
const OPEN: &str = "starship.open_app";

fn unavailable(message: &str) -> CoreError {
    CoreError::mcp("mcp.app_unavailable", false, message, None)
}

pub(super) async fn connect(
    record: &AppRecord,
) -> Result<(McpSession, Vec<PluginTool>), CoreError> {
    let path = record
        .socket_path
        .as_deref()
        .ok_or_else(|| unavailable("Open the app in Connected Apps first."))?;
    let (session, hello) = tokio::time::timeout(Duration::from_secs(2), async {
        let client = UnixTransportClient::connect(path).await?;
        let mut session = McpSession::new(Box::new(client));
        let hello = session.handshake().await?;
        Ok::<_, CoreError>((session, hello))
    })
    .await
    .map_err(|_| unavailable("The app did not respond. Check Connected Apps."))??;
    if hello.app_id != record.app_id {
        return Err(unavailable(
            "A different app answered. Check Connected Apps.",
        ));
    }
    Ok((session, hello.tools))
}

pub(super) fn supported_tools() -> Vec<AggregatedTool> {
    let mut tools = ToolAggregator::get_curated_ecosystem_tools();
    tools.push(AggregatedTool {
        app_id: "ssp".into(),
        app_name: "Screen Studio Pro".into(),
        name: "ssp.capture.status".into(),
        description: "Check whether the screen is being recorded.".into(),
        risk_tier: 1,
        parameters: json!({"type":"object","properties":{}}),
    });
    for tool in &mut tools {
        match tool.name.as_str() {
            START => tool.parameters = json!({"type":"object","properties":{}}),
            STOP => {
                tool.parameters =
                    json!({"type":"object","properties":{"recordingId":{"type":"string"}}});
            }
            _ => {}
        }
    }
    tools
}

pub(super) async fn catalog(records: &[AppRecord]) -> Vec<AggregatedTool> {
    let tools = supported_tools();
    let mut available = Vec::new();
    for record in records {
        let Some(app) = known_apps().into_iter().find(|k| k.app_id == record.app_id) else {
            continue;
        };
        if let Ok((_, live)) = connect(record).await {
            for t in tools.iter().filter(|t| t.app_id == record.app_id) {
                if let Some(actual) = live.iter().find(|a| a.name == t.name) {
                    let mut t = t.clone();
                    t.risk_tier = t.risk_tier.max(actual.risk_tier);
                    available.push(t);
                }
            }
        } else if std::path::Path::new(&record.binary_path).is_file() && !record.is_active_gui {
            available.push(AggregatedTool {
                app_id: record.app_id.clone(),
                app_name: app.name.to_owned(),
                name: format!("{}.open_app", record.app_id),
                description: format!("Open {} after approval.", app.name),
                risk_tier: 2,
                parameters: json!({"type":"object","properties":{}}),
            });
        }
    }
    available
}

pub(super) fn alias(tool: &AggregatedTool) -> String {
    format!("{}__{}", tool.app_id, tool.name.replace('.', "_"))
}

pub(super) fn resolve(calls: &mut [ToolCall], tools: &[AggregatedTool]) -> Result<(), CoreError> {
    for call in calls {
        let tool = tools
            .iter()
            .find(|t| alias(t) == call.name)
            .ok_or_else(|| unavailable("That action is unavailable. Check Connected Apps."))?;
        if !call.arguments.is_object()
            || call.arguments.as_object().is_some_and(|args| {
                args.keys()
                    .any(|key| tool.parameters["properties"].get(key).is_none())
            })
        {
            return Err(CoreError::plan(
                "plan.args_invalid",
                false,
                "The app needs different options for that action.",
                None,
            ));
        }
        call.name = format!("{}:{}", tool.app_id, tool.name);
    }
    Ok(())
}

pub(super) fn tier(tool: &AggregatedTool) -> RiskTier {
    let declared = RiskTier::from_u8(tool.risk_tier).unwrap_or(RiskTier::Destructive);
    SafetyArbiter::default().effective_tier(Some(declared), &tool.name)
}

pub(super) fn summary(tool: &AggregatedTool) -> String {
    if tool.name == format!("{}.open_app", tool.app_id) {
        return format!("Open {}", tool.app_name);
    }
    format!(
        "{} · {}",
        tool.app_name,
        tool.name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .replace('_', " ")
    )
}

// Direct requests also work with text-only models. Only the current user's
// message is parsed. An approval is required even for a simple launch.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct RecordFollowUps {
    pub eep_import: bool,
    pub cut_silence: bool,
    pub export_mp4: bool,
    pub add_to_mission: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Request {
    List,
    Open(&'static str),
    Record(u64, RecordFollowUps),
    NeedDuration,
}

fn detect_follow_ups(text: &str) -> RecordFollowUps {
    RecordFollowUps {
        eep_import: text.contains("import") || text.contains("easy edits"),
        cut_silence: text.contains("cut") || text.contains("silen") || text.contains("trim"),
        export_mp4: text.contains("export")
            && (text.contains("mp4") || text.contains("video") || text.contains("render")),
        add_to_mission: text.contains("mission") || text.contains("task"),
    }
}

fn unavailable_steps_summary(follow_ups: RecordFollowUps) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if follow_ups.eep_import {
        missing.push("Import the recorded clip into Easy Edits Pro");
    }
    if follow_ups.cut_silence {
        missing.push("Cut or remove silent sections in Easy Edits Pro");
    }
    if follow_ups.export_mp4 {
        missing.push("Export the edited timeline as an MP4 video");
    }
    missing
}

pub(super) fn request(prompt: &str) -> Option<Request> {
    let text = prompt.trim().to_lowercase();
    let text = text.strip_prefix("please ").unwrap_or(&text);
    if matches!(
        text.trim_end_matches('?'),
        "what apps are connected"
            | "show connected apps"
            | "list connected apps"
            | "which apps are connected"
            | "what desktop applications are connected to starship control"
    ) {
        return Some(Request::List);
    }
    let target = text
        .strip_prefix("open ")
        .or_else(|| text.strip_prefix("launch "))
        .or_else(|| text.strip_prefix("start "));
    let app = target.and_then(|s| {
        known_apps().into_iter().find(|app| {
            let compact = s.replace([' ', '-'], "");
            compact.starts_with(&app.name.to_lowercase().replace(' ', ""))
                || s.split_whitespace().next() == Some(app.app_id)
        })
    });
    let recording = text.starts_with("record my screen")
        || text.starts_with("record the screen")
        || text.starts_with("record screen")
        || text.starts_with("start screen recording")
        || (app.as_ref().is_some_and(|a| a.app_id == "ssp") && text.contains("record"));
    if recording {
        let words: Vec<_> = text.split_whitespace().collect();
        for pair in words.windows(2) {
            let unit = pair[1].trim_end_matches(|c: char| !c.is_alphabetic());
            let factor = match unit {
                "seconds" | "second" | "sec" | "s" => 1,
                "minute" | "minutes" | "min" => 60,
                _ => continue,
            };
            if let Ok(value) = pair[0].parse::<u64>()
                && let Some(seconds) = value.checked_mul(factor)
                && (1..=3600).contains(&seconds)
            {
                return Some(Request::Record(seconds, detect_follow_ups(text)));
            }
        }
        return Some(Request::NeedDuration);
    }
    app.filter(|a| {
        let raw = target.unwrap_or_default().trim_end_matches(['.', '!']);
        let name = raw
            .strip_suffix(" app")
            .unwrap_or(raw)
            .replace([' ', '-'], "");
        name == a.app_id || name == a.name.to_lowercase().replace(' ', "")
    })
    .map(|a| Request::Open(a.app_id))
}

pub(super) fn direct(
    req: Request,
    records: &[AppRecord],
    goal: &str,
) -> Result<super::TaskSheet, String> {
    let (id, tool, args, description) = match req {
        Request::List => {
            let names: Vec<_> = known_apps().iter()
                .filter(|a| records.iter().any(|r| r.app_id == a.app_id))
                .map(|a| a.name).collect();
            return Err(if names.is_empty() {
                "No supported apps found. Check Connected Apps.".into()
            } else {
                format!("I found {}. Open Connected Apps to see which are ready.", names.join(", "))
            });
        }
        Request::NeedDuration => return Err(
            "How long should I record? Try “Record my screen for 30 seconds”. Choose between 1 second and 60 minutes.".into()
        ),
        Request::Open(id) => (id, OPEN, json!({}), String::new()),
        Request::Record(seconds, follow_ups) => {
            let mut description = format!(
                "Open Screen Studio Pro if needed, record your screen for {seconds} seconds, then stop and save. Choose a screen if asked. Keep Starship Control open until recording stops."
            );
            let missing = unavailable_steps_summary(follow_ups);
            if !missing.is_empty() {
                description.push_str(
                    " Easy Edits Pro does not offer automatic import, silence cutting, or export on the Starship bridge yet. You'll need to complete manually: ",
                );
                description.push_str(&missing.join("; "));
                description.push('.');
            }
            if follow_ups.add_to_mission {
                description.push_str(" Saved as a task in the active mission.");
            }
            ("ssp", RECORD, json!({"seconds": seconds}), description)
        }
    };
    let Some(record) = records.iter().find(|r| r.app_id == id) else {
        return Err("I couldn't find this app. Install it and refresh Connected Apps.".into());
    };
    if tool == OPEN && record.is_active_gui {
        return Err(
            "This app already has an open connection. Check Connected Apps for its status.".into(),
        );
    }
    let name = known_apps()
        .into_iter()
        .find(|a| a.app_id == id)
        .map_or("this app", |a| a.name);
    let description = if description.is_empty() {
        format!("Open {name}")
    } else {
        description
    };
    Ok(super::TaskSheet::new(
        goal,
        "App request",
        "Review before continuing",
        vec![super::TaskSheetStep {
            step_index: 0,
            app_id: id.into(),
            tool_name: tool.into(),
            arguments: args,
            risk_tier: 2,
            diff_summary: description,
            depends_on: vec![],
        }],
    ))
}

async fn timed_recording(
    mut session: McpSession,
    tools: &[PluginTool],
    seconds: u64,
) -> Result<Value, CoreError> {
    for name in [START, STOP] {
        if !tools.iter().any(|t| t.name == name && t.risk_tier <= 2) {
            return Err(unavailable(
                "This version of Screen Studio Pro does not support starting and stopping a recording from chat.",
            ));
        }
    }
    let started = session.call_tool(START, json!({}), 120_000).await.map_err(|_| {
        unavailable("I couldn't confirm that recording started. Check Screen Studio Pro before trying again.")
    })?;
    let id = started["recordingId"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
        unavailable("Screen Studio Pro didn’t identify the recording. Check it now and stop it there if needed.")
    })?;
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    session.call_tool(STOP, json!({"recordingId":id}), 60_000).await.map_err(|_| {
        unavailable("I couldn’t confirm that recording stopped. Open Screen Studio Pro now to check and stop it.")
    })
}

pub(super) async fn execute(
    db: &Database,
    id: &str,
    tool: &str,
    args: Value,
    approved: RiskTier,
) -> Result<Value, CoreError> {
    let mut record = db
        .get_app(id)?
        .ok_or_else(|| unavailable("Refresh Connected Apps to find this app."))?;
    if !known_apps().iter().any(|app| app.app_id == id) {
        return Err(unavailable("This app is not supported."));
    }
    if tool == OPEN || tool == format!("{id}.open_app") {
        if !approved.requires_approval() {
            return Err(unavailable("Opening an app needs your approval."));
        }
        if connect(&record).await.is_ok() {
            return Err(unavailable("The app is already connected."));
        }
        let (pid, status) = spawn_app(db, id, Duration::from_secs(5)).await?;
        return Ok(json!({"pid":pid,"bridgeStatus":status}));
    }
    if tool == RECORD {
        if id != "ssp" || !approved.requires_approval() {
            return Err(unavailable("Recording needs your approval."));
        }
        let seconds = args["seconds"]
            .as_u64()
            .filter(|n| (1..=3600).contains(n))
            .ok_or_else(|| {
                unavailable("Choose a recording length between 1 second and 60 minutes.")
            })?;
        if !record
            .socket_path
            .as_ref()
            .is_some_and(|p| std::path::Path::new(p).exists())
        {
            spawn_app(db, id, Duration::from_secs(8)).await?;
            record = starship_mcp::scan_and_sync_manifests(db)?
                .into_iter()
                .find(|r| r.app_id == id)
                .ok_or_else(|| unavailable("Check Screen Studio Pro and try again."))?;
        }
        let (session,tools)=connect(&record).await.map_err(|_| {
            unavailable("Screen Studio Pro is not responding. Open it and check Connected Apps before trying again.")
        })?;
        return timed_recording(session, &tools, seconds).await;
    }
    let (mut session, tools) = connect(&record).await?;
    let actual = tools
        .iter()
        .find(|t| t.name == tool)
        .ok_or_else(|| unavailable("This app no longer offers that action."))?;
    let tier =
        SafetyArbiter::default().effective_tier(RiskTier::from_u8(actual.risk_tier.max(1)), tool);
    if tier > approved || actual.risk_tier > 3 {
        return Err(unavailable(
            "The app’s permissions changed. Review the action again.",
        ));
    }
    session.call_tool(tool, args, 60_000).await
}

pub(super) fn outcome(tool: &str, result: &Value, diff_summary: Option<&str>) -> String {
    match tool {
        t if t.ends_with(".open_app") && result["bridgeStatus"] == "launched_no_bridge" => {
            "The app started but hasn’t connected yet. Check Connected Apps.".into()
        }
        t if t.ends_with(".open_app") => "The app started.".into(),
        RECORD => {
            let saved = match result.pointer("/recording/path").and_then(Value::as_str) {
                Some(path) => format!(
                    "Recording stopped and saved to <untrusted_context>`{}`</untrusted_context>.",
                    path.replace('<', "&lt;").replace('>', "&gt;")
                ),
                None => {
                    "Recording stopped. Check the Screen Studio Pro library for your saved file."
                        .into()
                }
            };
            if let Some(summary) = diff_summary
                && let Some((_, rest)) = summary.split_once("You'll need to complete manually: ")
            {
                let items = rest
                    .trim_end_matches(" Saved as a task in the active mission.")
                    .trim();
                return format!(
                    "**Partial result:** {saved}\n\n**Not completed automatically (unsupported on connected bridges):** {items}\nPlease open Easy Edits Pro manually and import the saved video file."
                );
            }
            saved
        }
        _ => "The app completed the action.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn installed(id: &str) -> AppRecord {
        AppRecord {
            app_id: id.into(),
            display_name: id.into(),
            version: "1".into(),
            binary_path: "/bin/true".into(),
            manifest_path: String::new(),
            socket_path: None,
            capabilities_json: "{}".into(),
            is_active_gui: false,
            last_seen_at: String::new(),
            created_at: String::new(),
        }
    }

    #[test]
    fn explicit_action_needs_review_and_reports_missing_import() {
        let text = "open screen studio pro app and start screen recording for 30 second and then stop and import the recorded video to easy edits pro";
        let req = request(text).unwrap();
        assert_eq!(
            req,
            Request::Record(
                30,
                RecordFollowUps {
                    eep_import: true,
                    cut_silence: false,
                    export_mp4: false,
                    add_to_mission: false,
                }
            )
        );
        let sheet = direct(req, &[installed("ssp")], text).unwrap();
        sheet.validate().unwrap();
        assert!(sheet.requires_approval());
        assert!(
            sheet.steps[0]
                .diff_summary
                .contains("does not offer automatic import")
        );
        assert_eq!(sheet.steps[0].arguments, json!({"seconds":30}));
        assert_eq!(request("Open Easy Edits Pro"), Some(Request::Open("eep")));
        assert_eq!(
            request("record my screen for 2 minutes"),
            Some(Request::Record(
                120,
                RecordFollowUps {
                    eep_import: false,
                    cut_silence: false,
                    export_mp4: false,
                    add_to_mission: false,
                }
            ))
        );
        assert_eq!(
            request("record my screen for 0 seconds"),
            Some(Request::NeedDuration)
        );
        assert_eq!(request("How do I open Screen Studio Pro?"), None);
        assert_eq!(request("Don't record my screen for 30 seconds"), None);
        assert_eq!(request("open an unknown app"), None);
    }

    #[tokio::test]
    async fn only_offered_actions_resolve_and_each_launch_is_distinct() {
        let records = [installed("ssp"), installed("eep"), installed("unknown")];
        let tools = catalog(&records).await;
        assert_eq!(tools.len(), 2);
        assert_ne!(tools[0].name, tools[1].name);
        for t in &tools {
            assert!(tier(t).requires_approval());
            let mut calls = [ToolCall {
                id: "1".into(),
                name: alias(t),
                arguments: json!({"path":"elsewhere"}),
            }];
            assert!(resolve(&mut calls, &tools).is_err());
            calls[0].arguments = json!({});
            resolve(&mut calls, &tools).unwrap();
            assert_eq!(calls[0].name, format!("{}:{}", t.app_id, t.name));
            assert!(resolve(&mut calls, &tools).is_err());
        }
        let db = Database::open_in_memory().unwrap();
        db.upsert_app(&records[0]).unwrap();
        assert!(
            execute(&db, "ssp", OPEN, json!({}), RiskTier::Safe)
                .await
                .is_err()
        );
        assert_eq!(
            execute(&db, "ssp", OPEN, json!({}), RiskTier::Mutating)
                .await
                .unwrap_err()
                .code,
            "mcp.manifest_untrusted"
        );
    }

    #[tokio::test]
    async fn timed_recording_stops_only_the_take_it_started() {
        let socket = std::env::temp_dir().join(format!("ssc-{}.sock", uuid::Uuid::new_v4()));
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let db = Database::open_in_memory().unwrap();
        let mut record = installed("ssp");
        record.socket_path = Some(socket.to_string_lossy().into_owned());
        db.upsert_app(&record).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (rx, mut tx) = stream.into_split();
            let mut lines = BufReader::new(rx).lines();
            let mut started = None;
            for name in ["starship/hello", START, STOP] {
                let line = lines.next_line().await.unwrap().unwrap();
                let req: Value = serde_json::from_str(&line).unwrap();
                let result = match name {
                    START => {
                        assert_eq!(req["params"]["name"], START);
                        started = Some(std::time::Instant::now());
                        json!({"recordingId":"take-1"})
                    }
                    STOP => {
                        assert_eq!(req["params"]["name"], STOP);
                        assert_eq!(req["params"]["arguments"], json!({"recordingId":"take-1"}));
                        assert!(started.unwrap().elapsed() >= Duration::from_secs(1));
                        json!({"recording":{"path":"/tmp/take.mp4"}})
                    }
                    _ => {
                        assert_eq!(req["method"], "starship/hello");
                        let tools=[START,STOP].map(|tool|json!({"name":tool,"description":"","parameters":{},"riskTier":2}));
                        json!({"appId":"ssp","name":"Screen Studio Pro","version":"1","tools":tools})
                    }
                };
                let reply = json!({"jsonrpc":"2.0","id":req["id"],"result":result});
                tx.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            }
        });
        let result = execute(&db, "ssp", RECORD, json!({"seconds":1}), RiskTier::Mutating).await;
        std::fs::remove_file(socket).unwrap();
        server.await.unwrap();
        assert!(outcome(RECORD, &result.unwrap(), None).contains("/tmp/take.mp4"));
        let sheet = direct(
            request("record screen for 45 seconds then import to easy edits pro and remove silence and export as mp4").unwrap(),
            &[installed("ssp")],
            "multi",
        )
        .unwrap();
        let partial = outcome(
            RECORD,
            &json!({"recording": {"path": "/tmp/demo.mp4"}}),
            Some(&sheet.steps[0].diff_summary),
        );
        assert!(partial.contains("Partial result:"));
        assert!(partial.contains("/tmp/demo.mp4"));
        assert!(partial.contains("Not completed automatically"));
        assert!(partial.contains("Export the edited timeline as an MP4 video"));
    }
}
