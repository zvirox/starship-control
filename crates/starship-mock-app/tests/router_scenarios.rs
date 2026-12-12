//! Router-level integration tests that drive the **real** stdio transport
//! against `starship-mock-app` scenarios (Phase 17E, task 17.41).
//!
//! These exercise the same `HybridExecutionRouter` path the mission runner uses:
//! trust-on-first-use → binary spawn → MCP handshake → tool call → typed error
//! on crash/hang. The mock app is a real process speaking JSON-RPC 2.0, not a
//! canned in-process stub.

use serde_json::json;
use starship_db::{AppRecord, Database};
use starship_mcp::{HybridExecutionRouter, SecurityVerifier};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn scenarios_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios")
}

fn scenario_path(scenario: &str) -> PathBuf {
    scenarios_dir().join(format!("{scenario}.json"))
}

/// Writes an executable wrapper that always runs the mock app with the given
/// scenario, because the router only passes `--mcp`. `timeout` bounds the child
/// so a hung scenario cannot outlive the test (the router intentionally has no
/// kill-on-drop).
fn install_wrapper(app_id: &str, scenario: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("router-scenarios");
    std::fs::create_dir_all(&dir).expect("create wrapper dir");
    let script = dir.join(format!("{app_id}.sh"));
    let contents = format!(
        "#!/bin/sh\nexec timeout 5 \"{}\" --mcp --scenario \"{}\"\n",
        env!("CARGO_BIN_EXE_starship-mock-app"),
        scenario_path(scenario).display()
    );
    std::fs::write(&script, contents).expect("write wrapper");
    let mut perms = std::fs::metadata(&script)
        .expect("stat wrapper")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod wrapper");
    script
}

fn trusted_router(app_id: &str, scenario: &str) -> (Database, HybridExecutionRouter) {
    let db = Database::open_in_memory().expect("in-memory db");
    let binary = install_wrapper(app_id, scenario);
    db.upsert_app(&AppRecord {
        app_id: app_id.to_string(),
        display_name: "Router Scenario Mock".to_string(),
        version: "0.1.0".to_string(),
        binary_path: binary.to_string_lossy().to_string(),
        manifest_path: String::new(),
        socket_path: None,
        capabilities_json: "[]".to_string(),
        is_active_gui: false,
        last_seen_at: starship_mcp::now_utc(),
        created_at: starship_mcp::now_utc(),
    })
    .expect("upsert app");
    re_trust(&db, app_id, &binary);
    let router = HybridExecutionRouter::new(db.clone());
    (db, router)
}

fn re_trust(db: &Database, app_id: &str, binary: &Path) {
    let hash = SecurityVerifier::compute_binary_hash(binary).expect("hash wrapper");
    db.trust_app(app_id, &binary.to_string_lossy(), &hash)
        .expect("trust wrapper");
}

#[tokio::test]
async fn healthy_scenario_returns_the_real_tool_result() {
    let (_db, router) = trusted_router("router-healthy", "healthy");
    let result = router
        .route_and_call("router-healthy", "mock.inspect", json!({}), 5_000)
        .await
        .expect("healthy call succeeds");
    assert_eq!(result["status"], "ok");
}

#[tokio::test]
async fn crash_scenario_surfaces_a_typed_transport_error() {
    let (_db, router) = trusted_router("router-crash", "crash");
    let err = router
        .route_and_call("router-crash", "mock.inspect", json!({}), 5_000)
        .await
        .expect_err("crash must not be reported as success");
    assert_eq!(err.code, "mcp.socket_unreachable");
    assert!(err.retryable);
    assert_ne!(err.user_message, "");
}

#[tokio::test]
async fn hang_scenario_is_bounded_by_the_call_timeout() {
    let (_db, router) = trusted_router("router-hang", "hang");
    let started = Instant::now();
    let err = router
        .route_and_call("router-hang", "mock.inspect", json!({}), 300)
        .await
        .expect_err("hang must time out");
    assert_eq!(err.code, "mcp.execution_failed");
    assert!(err.retryable);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "timeout was not enforced: {:?}",
        started.elapsed()
    );
    assert_eq!(err.details.expect("details")["timeoutMs"], 300);
}

#[tokio::test]
async fn slow_progress_scenario_still_completes() {
    let (_db, router) = trusted_router("router-slow", "slow_progress");
    let started = Instant::now();
    let result = router
        .route_and_call("router-slow", "mock.inspect", json!({}), 5_000)
        .await
        .expect("slow progress still returns a result");
    assert_eq!(result["status"], "ok");
    // 4 progress steps * 40 ms must actually be streamed, not skipped.
    assert!(
        started.elapsed() >= Duration::from_millis(120),
        "slow_progress finished too fast: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_repaired_app_can_be_retried_after_re_approval() {
    let (db, router) = trusted_router("router-recovery", "crash");
    let first = router
        .route_and_call("router-recovery", "mock.inspect", json!({}), 5_000)
        .await
        .expect_err("first attempt crashes");
    assert_eq!(first.code, "mcp.socket_unreachable");

    // Repair the app (healthy wrapper at the same path) and re-approve it.
    let binary = install_wrapper("router-recovery", "healthy");
    re_trust(&db, "router-recovery", &binary);

    let retried = router
        .route_and_call("router-recovery", "mock.inspect", json!({}), 5_000)
        .await
        .expect("retry after recovery succeeds");
    assert_eq!(retried["status"], "ok");
}

#[tokio::test]
async fn an_untrusted_binary_is_never_executed() {
    let db = Database::open_in_memory().expect("in-memory db");
    let binary = install_wrapper("router-untrusted", "healthy");
    db.upsert_app(&AppRecord {
        app_id: "router-untrusted".to_string(),
        display_name: "Untrusted".to_string(),
        version: "0.1.0".to_string(),
        binary_path: binary.to_string_lossy().to_string(),
        manifest_path: String::new(),
        socket_path: None,
        capabilities_json: "[]".to_string(),
        is_active_gui: false,
        last_seen_at: starship_mcp::now_utc(),
        created_at: starship_mcp::now_utc(),
    })
    .expect("upsert app");

    let router = HybridExecutionRouter::new(db);
    let err = router
        .route_and_call("router-untrusted", "mock.inspect", json!({}), 5_000)
        .await
        .expect_err("untrusted binary must be refused");
    assert_eq!(err.code, "mcp.manifest_untrusted");
}
