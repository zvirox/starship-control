//! Verification and classification of discovered apps (Phase 17D, task 17.31).
//!
//! Discovery reads metadata and checks existing sockets only. Desktop binaries
//! may open a GUI even for `--version` or `--mcp`. Their startup writes can
//! trigger another scan, so even a failed handshake must never spawn a child.

use crate::discovery::{DiscoveredApp, KnownApp};
use crate::{StdioTransportClient, UnixTransportClient};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// How usable a discovered app is right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppClassification {
    /// Handshake succeeded and the tool catalog is available.
    McpReady,
    /// A bridge socket exists but the MCP handshake failed (e.g. EEP's custom bridge).
    BridgeIncompatible,
    /// An executable was found. No live bridge was available to verify.
    BinaryOnly,
    /// Nothing was found on this machine.
    NotInstalled,
}

impl AppClassification {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::McpReady => "mcp_ready",
            Self::BridgeIncompatible => "bridge_incompatible",
            Self::BinaryOnly => "binary_only",
            Self::NotInstalled => "not_installed",
        }
    }
}

/// The outcome of verifying one app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationResult {
    pub app_id: String,
    pub name: String,
    pub classification: AppClassification,
    pub version: Option<String>,
    pub tool_count: usize,
    pub reason: String,
    pub suggested_action: Option<String>,
}

/// Check an existing bridge without starting the application.
pub async fn verify_app(app: &DiscoveredApp, timeout: Duration) -> VerificationResult {
    if let Some(sock) = app.socket_path.as_deref()
        && Path::new(sock).exists()
    {
        return match probe_socket(sock, timeout).await {
            Ok(hello) => ready(app, &hello.version, hello.tools.len()),
            Err(err) => bridge_incompatible(app, &err.to_string()),
        };
    }

    if app
        .binary_path
        .as_deref()
        .is_some_and(|bin| crate::discovery::is_executable(Path::new(bin)))
    {
        return binary_only(app);
    }

    not_installed(app)
}

/// Verifies every discovered app, and returns a `not_installed` row for each
/// known app that was not found (so the UI can show a download link).
pub async fn verify_all(
    apps: &[DiscoveredApp],
    known: &[KnownApp],
    timeout: Duration,
) -> Vec<VerificationResult> {
    let mut out = Vec::new();
    for app in apps {
        out.push(verify_app(app, timeout).await);
    }
    for known_app in known {
        if !apps.iter().any(|a| a.app_id == known_app.app_id) {
            out.push(VerificationResult {
                app_id: known_app.app_id.to_string(),
                name: known_app.name.to_string(),
                classification: AppClassification::NotInstalled,
                version: None,
                tool_count: 0,
                reason: format!("{} is not installed", known_app.name),
                suggested_action: Some(format!("Install {} to enable its tools", known_app.name)),
            });
        }
    }
    out
}

async fn probe_socket(
    sock: &str,
    timeout: Duration,
) -> Result<starship_plugin::HelloResult, starship_core::CoreError> {
    let mut client = tokio::time::timeout(timeout, UnixTransportClient::connect(sock))
        .await
        .map_err(|_| timeout_err("connect"))??;
    tokio::time::timeout(timeout, client.handshake())
        .await
        .map_err(|_| timeout_err("handshake"))?
}

/// Probes a binary's stdio MCP surface and returns its advertised tools
/// (17.44 dynamic catalog resolution). Bounded by `timeout`; the child is
/// killed on drop. Errors are typed `CoreError`s — callers treat failure
/// as "app not live-probed", never as an invented tool list.
pub async fn probe_stdio_tools(
    bin: &str,
    timeout: Duration,
) -> Result<Vec<starship_plugin::PluginTool>, starship_core::CoreError> {
    let hello = probe_stdio(bin, timeout).await?;
    Ok(hello.tools)
}

async fn probe_stdio(
    bin: &str,
    timeout: Duration,
) -> Result<starship_plugin::HelloResult, starship_core::CoreError> {
    let client = StdioTransportClient::spawn(bin, &["--mcp"])?;
    let mut session = crate::McpSession::new(Box::new(client));
    tokio::time::timeout(timeout, session.handshake())
        .await
        .map_err(|_| timeout_err("handshake"))?
}

/// Result of a sibling-app contract check (task 17.36): handshake,
/// `tools/list`, and one safe Tier-1 `tools/call` against the real binary.
#[derive(Debug, Clone)]
pub struct AppContractReport {
    pub app_id: String,
    pub name: String,
    pub version: String,
    /// Tool names advertised by `tools/list`, in advertised order.
    pub tools: Vec<String>,
    /// The Tier-1 tool with no required parameters that was called, if any.
    pub safe_tool: Option<String>,
    pub safe_call_ok: bool,
    pub safe_call_error: Option<String>,
    pub safe_call_latency_ms: u64,
}

/// Runs the 17.36 contract against a real binary over stdio `--mcp`:
/// `starship/hello` handshake → `tools/list` → one safe `tools/call`
/// (first Tier-1 tool requiring no parameters). Every stage is bounded by
/// `timeout`; the child is killed on drop/error.
pub async fn run_app_contract(
    binary: &str,
    timeout: Duration,
) -> Result<AppContractReport, starship_core::CoreError> {
    let client = StdioTransportClient::spawn(binary, &["--mcp"])?;
    let mut session = crate::McpSession::new(Box::new(client));

    let hello = tokio::time::timeout(timeout, session.handshake())
        .await
        .map_err(|_| timeout_err("handshake"))??;

    let tools = tokio::time::timeout(timeout, session.list_tools())
        .await
        .map_err(|_| timeout_err("tools/list"))??;

    // Safe = read-only tiers (0 = status probes in SSP's convention,
    // 1 = safe in Starship's) with no required parameters.
    let safe_tool = tools
        .iter()
        .find(|tool| tool.risk_tier <= 1 && tool_requires_nothing(&tool.parameters))
        .map(|tool| tool.name.clone());

    let (safe_call_ok, safe_call_error, latency_ms) = match &safe_tool {
        Some(name) => {
            let started = std::time::Instant::now();
            let outcome = tokio::time::timeout(
                timeout,
                session.call_tool(
                    name,
                    serde_json::json!({}),
                    u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                ),
            )
            .await;
            let latency = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            match outcome {
                Ok(Ok(_)) => (true, None, latency),
                Ok(Err(err)) => (false, Some(err.user_message), latency),
                Err(_) => (
                    false,
                    Some(format!("tools/call timed out after {timeout:?}")),
                    latency,
                ),
            }
        }
        None => (
            false,
            Some("no Tier-0/1 tool with no required parameters to call safely".to_string()),
            0,
        ),
    };

    Ok(AppContractReport {
        app_id: hello.app_id,
        name: hello.name,
        version: hello.version,
        tools: tools.into_iter().map(|tool| tool.name).collect(),
        safe_tool,
        safe_call_ok,
        safe_call_error,
        safe_call_latency_ms: latency_ms,
    })
}

fn tool_requires_nothing(parameters: &serde_json::Value) -> bool {
    match parameters.get("required") {
        None => true,
        Some(serde_json::Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

fn timeout_err(stage: &str) -> starship_core::CoreError {
    starship_core::CoreError::mcp(
        "mcp.handshake_timeout",
        true,
        format!("MCP {stage} timed out"),
        None,
    )
}

fn ready(app: &DiscoveredApp, version: &str, tool_count: usize) -> VerificationResult {
    let resolved = if app.version.is_empty() {
        version.to_string()
    } else {
        app.version.clone()
    };
    VerificationResult {
        app_id: app.app_id.clone(),
        name: app.name.clone(),
        classification: AppClassification::McpReady,
        version: (!resolved.is_empty()).then_some(resolved),
        tool_count,
        reason: format!("MCP handshake succeeded with {tool_count} tool(s)"),
        suggested_action: None,
    }
}

fn bridge_incompatible(app: &DiscoveredApp, err: &str) -> VerificationResult {
    VerificationResult {
        app_id: app.app_id.clone(),
        name: app.name.clone(),
        classification: AppClassification::BridgeIncompatible,
        version: (!app.version.is_empty()).then_some(app.version.clone()),
        tool_count: 0,
        reason: format!("Bridge socket present but MCP handshake failed: {err}"),
        suggested_action: Some(
            "Check that the app is running and supports the MCP bridge.".to_string(),
        ),
    }
}

fn binary_only(app: &DiscoveredApp) -> VerificationResult {
    VerificationResult {
        app_id: app.app_id.clone(),
        name: app.name.clone(),
        classification: AppClassification::BinaryOnly,
        version: (!app.version.is_empty()).then(|| app.version.clone()),
        tool_count: 0,
        reason: "Installed. No live bridge detected.".to_string(),
        suggested_action: Some("Open the app to check its bridge.".to_string()),
    }
}

fn not_installed(app: &DiscoveredApp) -> VerificationResult {
    VerificationResult {
        app_id: app.app_id.clone(),
        name: app.name.clone(),
        classification: AppClassification::NotInstalled,
        version: None,
        tool_count: 0,
        reason: format!("{} is not installed", app.name),
        suggested_action: Some(format!("Install {} to enable its tools", app.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::DiscoverySource;
    use std::fs;
    use tempfile::TempDir;

    fn app_with(app_id: &str, binary: Option<&str>, socket: Option<&str>) -> DiscoveredApp {
        DiscoveredApp {
            app_id: app_id.to_string(),
            name: app_id.to_string(),
            version: String::new(),
            binary_path: binary.map(str::to_string),
            source: DiscoverySource::Path,
            socket_path: socket.map(str::to_string),
            manifest_path: None,
            capabilities: serde_json::Value::Null,
        }
    }

    #[tokio::test]
    async fn repeated_discovery_never_executes_installed_apps() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new().unwrap();
        let known = crate::known_apps();
        for app in &known {
            let bin = tmp.path().join(app.aliases[0]);
            fs::write(&bin, "#!/bin/sh\necho \"$0 $*\" >> \"${0%/*}/launches\"\n").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut apps = crate::scan_path_dirs(&[tmp.path().to_path_buf()], &known);
        assert_eq!(apps.len(), known.len());
        apps[0].version = "1.4.2".to_string();
        for _ in 0..2 {
            let results = verify_all(&apps, &known, Duration::from_secs(2)).await;
            let launches = tmp.path().join("launches");
            assert!(
                !launches.exists(),
                "Unexpected launches:\n{}",
                fs::read_to_string(launches).unwrap()
            );
            assert!(results.iter().all(|r| r.classification == AppClassification::BinaryOnly && r.tool_count == 0));
            assert_eq!(results[0].version.as_deref(), Some("1.4.2"));
            assert!(results[1].version.is_none());
        }
    }

    #[tokio::test]
    async fn app_contract_handshakes_lists_and_calls_a_safe_tool() {
        let tmp = TempDir::new().unwrap();
        let bin = tmp.path().join("stub-mcp");
        // Minimal JSON-RPC stub: answers starship/hello, tools/list, tools/call.
        fs::write(
            &bin,
            "#!/bin/sh\n\
             while IFS= read -r line; do\n\
               id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\": *\\([0-9][0-9]*\\).*/\\1/p')\n\
               [ -z \"$id\" ] && id=0\n\
               case \"$line\" in\n\
                 *starship/hello*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"appId\":\"stub\",\"name\":\"Stub App\",\"version\":\"9.9\",\"tools\":[]}}\\n' \"$id\" ;;\n\
                 *tools/list*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"tools\":[{\"name\":\"stub.health\",\"description\":\"h\",\"riskTier\":1,\"parameters\":{\"type\":\"object\",\"properties\":{}}}]}}\\n' \"$id\" ;;\n\
                 *tools/call*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"ok\":true}}\\n' \"$id\" ;;\n\
               esac\n\
             done\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&bin, perms).unwrap();
        }

        let report = run_app_contract(bin.to_str().unwrap(), Duration::from_secs(5))
            .await
            .expect("contract should pass against the stub");
        assert_eq!(report.app_id, "stub");
        assert_eq!(report.version, "9.9");
        assert_eq!(report.tools, vec!["stub.health".to_string()]);
        assert_eq!(report.safe_tool.as_deref(), Some("stub.health"));
        assert!(
            report.safe_call_ok,
            "safe call failed: {:?}",
            report.safe_call_error
        );
    }

    fn write_stdio_stub(dir: &std::path::Path) -> std::path::PathBuf {
        let bin = dir.join("stub-mcp");
        fs::write(
            &bin,
            "#!/bin/sh\n\
             while IFS= read -r line; do\n\
               id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\": *\\([0-9][0-9]*\\).*/\\1/p')\n\
               [ -z \"$id\" ] && id=0\n\
               case \"$line\" in\n\
                 *starship/hello*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"appId\":\"stub\",\"name\":\"Stub App\",\"version\":\"9.9\",\"tools\":[{\"name\":\"stub.health\",\"description\":\"h\",\"riskTier\":1,\"parameters\":{\"type\":\"object\",\"properties\":{}}}]}}\\n' \"$id\" ;;\n\
                 *tools/list*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"tools\":[{\"name\":\"stub.health\",\"description\":\"h\",\"riskTier\":1,\"parameters\":{\"type\":\"object\",\"properties\":{}}}]}}\\n' \"$id\" ;;\n\
                 *tools/call*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"ok\":true}}\\n' \"$id\" ;;\n\
               esac\n\
             done\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&bin, perms).unwrap();
        }
        bin
    }

    #[tokio::test]
    async fn dead_socket_never_falls_back_to_stdio_during_discovery() {
        let tmp = TempDir::new().unwrap();
        let bin = write_stdio_stub(tmp.path());
        // A socket path that exists but refuses connections (regular file).
        let sock = tmp.path().join("dead.sock");
        fs::write(&sock, "").unwrap();

        let app = app_with(
            "stub",
            Some(bin.to_str().unwrap()),
            Some(sock.to_str().unwrap()),
        );
        let result = verify_app(&app, Duration::from_secs(5)).await;
        assert_eq!(result.classification, AppClassification::BridgeIncompatible);
        assert_eq!(result.tool_count, 0);
    }

    #[tokio::test]
    async fn probe_stdio_tools_returns_advertised_tools() {
        let tmp = TempDir::new().unwrap();
        let bin = write_stdio_stub(tmp.path());
        let tools = probe_stdio_tools(bin.to_str().unwrap(), Duration::from_secs(5))
            .await
            .expect("probe should succeed against the stub");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "stub.health");
        assert_eq!(tools[0].risk_tier, 1);
    }

    #[tokio::test]
    async fn missing_app_is_not_installed() {
        let app = app_with("nope", None, None);
        let result = verify_app(&app, Duration::from_secs(2)).await;
        assert_eq!(result.classification, AppClassification::NotInstalled);
    }

    #[tokio::test]
    async fn explicit_stdio_probe_times_out_on_a_hanging_binary() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new().unwrap();
        let bin = tmp.path().join("hanging-app");
        fs::write(&bin, "#!/bin/sh\nexec sleep 10\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let started = std::time::Instant::now();
        let err = probe_stdio_tools(bin.to_str().unwrap(), Duration::from_millis(200))
            .await
            .unwrap_err();
        assert_eq!(err.code, "mcp.handshake_timeout");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn socket_with_mcp_handshake_is_mcp_ready() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::thread;

        let tmp = TempDir::new().unwrap();
        let sock = tmp.path().join("stub.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let sock_clone = sock.clone();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let id = req
                        .get("id")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1);
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0", "id": id,
                        "result": { "appId": "stub", "name": "Stub", "version": "2.0.0", "tools": [ {"name": "stub.ping", "description": "p", "riskTier": 1, "parameters": {}} ] }
                    });
                    let _ = writeln!(stream, "{resp}");
                    let _ = stream.flush();
                }
            }
        });

        let app = app_with("stub", None, Some(sock_clone.to_str().unwrap()));
        let result = verify_app(&app, Duration::from_secs(2)).await;
        let _ = handle.join();
        assert_eq!(result.classification, AppClassification::McpReady);
        assert_eq!(result.tool_count, 1);
        assert_eq!(result.version.as_deref(), Some("2.0.0"));
    }
}
