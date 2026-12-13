//! Diagnostics engine (Phase 17F, task 17.50): real, honest checks.
//!
//! Every check returns PASS / FAIL / SKIPPED with the real reason and a fix
//! hint. Nothing is simulated: a check passes only when the underlying
//! resource actually works.

use crate::health_service::HealthService;
use serde::{Deserialize, Serialize};
use starship_db::Database;
use starship_mcp::{AppClassification, DiscoveryRoots, discover, known_apps, verify_app};
use std::time::Duration;
use tauri::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus {
    Pass,
    Fail,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticCheck {
    pub id: String,
    pub name: String,
    pub status: CheckStatus,
    pub reason: String,
    pub fix_hint: Option<String>,
}

impl DiagnosticCheck {
    fn pass(id: &str, name: &str, reason: impl Into<String>) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            status: CheckStatus::Pass,
            reason: reason.into(),
            fix_hint: None,
        }
    }
    fn fail(id: &str, name: &str, reason: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            status: CheckStatus::Fail,
            reason: reason.into(),
            fix_hint: Some(fix.into()),
        }
    }
    fn skip(id: &str, name: &str, reason: impl Into<String>) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            status: CheckStatus::Skipped,
            reason: reason.into(),
            fix_hint: None,
        }
    }
}

/// Runs every diagnostic check against the real system state.
pub async fn run_all_checks(db: &Database, health: Option<&HealthService>) -> Vec<DiagnosticCheck> {
    run_all_checks_bounded(db, health, Duration::from_secs(5)).await
}

/// Same as [`run_all_checks`], with an explicit bound on each network probe so
/// the diagnostics screen cannot hang on an unreachable provider.
pub async fn run_all_checks_bounded(
    db: &Database,
    health: Option<&HealthService>,
    probe_timeout: Duration,
) -> Vec<DiagnosticCheck> {
    let mut checks = Vec::new();

    // 1. Database + migrations.
    match db.list_apps() {
        Ok(_) => checks.push(DiagnosticCheck::pass(
            "db",
            "Database",
            "Opened and migrations current",
        )),
        Err(err) => checks.push(DiagnosticCheck::fail(
            "db",
            "Database",
            err.user_message,
            "Check the database file path and permissions",
        )),
    }

    // 2. Apps: per known app — found, classification, tool count.
    let roots = DiscoveryRoots::detect();
    let discovered = discover(&roots, &known_apps());
    for known in known_apps() {
        let app_id = known.app_id;
        let name = known.name;
        if let Some(app) = discovered.iter().find(|a| a.app_id == app_id) {
            let result = verify_app(app, Duration::from_secs(2)).await;
            let status = match result.classification {
                AppClassification::McpReady => CheckStatus::Pass,
                AppClassification::BridgeIncompatible => CheckStatus::Fail,
                AppClassification::BinaryOnly | AppClassification::NotInstalled => {
                    CheckStatus::Skipped
                }
            };
            let reason = format!("{} · {}", result.classification.label(), result.reason);
            let fix = result.suggested_action;
            checks.push(DiagnosticCheck {
                id: format!("app_{app_id}"),
                name: format!("App: {name}"),
                status,
                reason,
                fix_hint: fix,
            });
        } else {
            checks.push(DiagnosticCheck::skip(
                &format!("app_{app_id}"),
                &format!("App: {name}"),
                "Not installed",
            ));
        }
    }

    // 3. Providers: configured providers are probed for real. A key alone is
    // not evidence that inference works.
    for provider in ["openai", "anthropic", "gemini", "openrouter"] {
        match db.get_provider_config(provider) {
            Ok(Some(cfg)) if cfg.api_key_encrypted.is_some() => {
                match tokio::time::timeout(
                    probe_timeout,
                    crate::ipc::commands::refresh_provider_models(db, provider),
                )
                .await
                {
                    Ok(Ok(models)) => checks.push(DiagnosticCheck::pass(
                        &format!("provider_{provider}"),
                        &format!("Provider: {provider}"),
                        format!("Connected; {} model(s) discovered", models.len()),
                    )),
                    Ok(Err(err)) => checks.push(DiagnosticCheck::fail(
                        &format!("provider_{provider}"),
                        &format!("Provider: {provider}"),
                        err.user_message,
                        "Check the API key and base URL in Settings",
                    )),
                    Err(_) => checks.push(DiagnosticCheck::fail(
                        &format!("provider_{provider}"),
                        &format!("Provider: {provider}"),
                        format!(
                            "Connection timed out after {} ms",
                            probe_timeout.as_millis()
                        ),
                        "Check network access and the provider base URL",
                    )),
                }
            }
            Ok(_) => checks.push(DiagnosticCheck::skip(
                &format!("provider_{provider}"),
                &format!("Provider: {provider}"),
                "No API key configured",
            )),
            Err(err) => checks.push(DiagnosticCheck::fail(
                &format!("provider_{provider}"),
                &format!("Provider: {provider}"),
                err.user_message,
                "Re-enter the API key in Settings",
            )),
        }
    }

    // 4. Local inference runtime: the real `llama-server` binary must resolve.
    match starship_infer::local::sidecar::LlamaSidecar::locate_runtime(None) {
        Ok(path) => checks.push(DiagnosticCheck::pass(
            "llama_runtime",
            "Local inference runtime",
            format!("llama-server found at {}", path.display()),
        )),
        Err(err) => checks.push(DiagnosticCheck::fail(
            "llama_runtime",
            "Local inference runtime",
            err.user_message,
            "Install llama.cpp or set STARSHIP_LLAMA_SERVER",
        )),
    }

    // 5. Local models: the GGUF file must exist and be non-empty.
    match db.list_models() {
        Ok(models) => {
            let local: Vec<_> = models
                .iter()
                .filter(|m| m.provider_type == "local_gguf")
                .collect();
            if local.is_empty() {
                checks.push(DiagnosticCheck::skip(
                    "local_model",
                    "Local model",
                    "No local GGUF model configured",
                ));
            } else {
                for model in local {
                    let check = model.file_path.as_ref().and_then(|p| {
                        std::fs::metadata(p)
                            .ok()
                            .map(|meta| (p.clone(), meta.len()))
                    });
                    match check {
                        Some((path, len)) if len > 0 => checks.push(DiagnosticCheck::pass(
                            &format!("local_model_{}", model.id),
                            &format!("Local model: {}", model.name),
                            format!("{} ({} MiB)", path, len / (1024 * 1024)),
                        )),
                        Some((path, _)) => checks.push(DiagnosticCheck::fail(
                            &format!("local_model_{}", model.id),
                            &format!("Local model: {}", model.name),
                            format!("{path} is empty"),
                            "Re-download the model in the Models tab",
                        )),
                        None => checks.push(DiagnosticCheck::fail(
                            &format!("local_model_{}", model.id),
                            &format!("Local model: {}", model.name),
                            "Model file missing",
                            "Re-download the model in the Models tab",
                        )),
                    }
                }
            }
        }
        Err(err) => checks.push(DiagnosticCheck::fail(
            "local_model",
            "Local model",
            err.user_message,
            "Check the database",
        )),
    }

    // 6. Health sampler: sample the real system instead of assuming PASS.
    match health {
        Some(service) => match service.get_snapshot() {
            Ok(snapshot) => {
                let cpu = snapshot
                    .sample
                    .cpu
                    .as_ref()
                    .map_or(0.0, |c| c.global_util_pct);
                let avail_mb = snapshot
                    .sample
                    .memory
                    .as_ref()
                    .map_or(0, |m| m.available_bytes / (1024 * 1024));
                checks.push(DiagnosticCheck::pass(
                    "health",
                    "Health sampler",
                    format!("Live sample: CPU {cpu:.1}%, {avail_mb} MiB RAM available"),
                ));
            }
            Err(err) => checks.push(DiagnosticCheck::fail(
                "health",
                "Health sampler",
                err.user_message,
                "Restart the app; the health monitor lock is poisoned",
            )),
        },
        None => checks.push(DiagnosticCheck::skip(
            "health",
            "Health sampler",
            "Health service unavailable in this context",
        )),
    }

    checks
}
/// Runs all diagnostics checks (Settings → Diagnostics → Run all checks).
#[tauri::command]
pub async fn cmd_diagnostics_run_all(
    db: State<'_, Database>,
    health: State<'_, std::sync::Arc<HealthService>>,
) -> Result<Vec<DiagnosticCheck>, starship_core::CoreError> {
    Ok(run_all_checks(db.inner(), Some(health.inner().as_ref())).await)
}

/// Machine-readable diagnostics export (task 17.51). Includes the generation
/// time and every check, so it can be attached to a bug report.
#[tauri::command]
pub async fn cmd_diagnostics_export(
    db: State<'_, Database>,
    health: State<'_, std::sync::Arc<HealthService>>,
) -> Result<serde_json::Value, starship_core::CoreError> {
    let checks = run_all_checks(db.inner(), Some(health.inner().as_ref())).await;
    Ok(serde_json::json!({
        "generatedAt": starship_mcp::now_utc(),
        "checks": checks,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_is_skipped_without_a_service_instead_of_faked_as_pass() {
        let db = Database::open_in_memory().expect("in-memory db");
        let checks = run_all_checks_bounded(&db, None, Duration::from_millis(50)).await;

        let health = checks
            .iter()
            .find(|check| check.id == "health")
            .expect("health check present");
        assert_eq!(health.status, CheckStatus::Skipped);

        let database = checks
            .iter()
            .find(|check| check.id == "db")
            .expect("db check present");
        assert_eq!(database.status, CheckStatus::Pass);
    }

    #[test]
    fn diagnostics_serialize_with_the_ui_contract() {
        let check = DiagnosticCheck::pass("db", "Database", "ok");
        let json = serde_json::to_value(&check).expect("serialize");
        assert_eq!(json["status"], "pass");
        assert!(json.get("fixHint").is_some());
    }
}
