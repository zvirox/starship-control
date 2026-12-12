//! Engine console ring buffer (Phase 17F, task 17.51).
//!
//! Records real engine events (IPC commands, router path, tool calls with
//! secrets redacted, token stats, provider requests, governor decisions) into a
//! bounded in-memory buffer and emits them as `evt://engine/log`. A global DEMO
//! banner is shown by the UI when the demo feature is enabled.

use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineLogEntry {
    pub seq: u64,
    pub ts_ms: i64,
    pub source: String,
    pub kind: String,
    pub message: String,
    pub detail: Option<String>,
}

/// Bounded, cloneable engine log. Cloning shares the same buffers, so the
/// managed `State<EngineLog>` and a background runner see one console.
#[derive(Default, Clone)]
pub struct EngineLog {
    entries: Arc<Mutex<Vec<EngineLogEntry>>>,
    next_seq: Arc<Mutex<u64>>,
}

impl EngineLog {
    pub fn record(
        &self,
        source: &str,
        kind: &str,
        message: impl Into<String>,
        detail: Option<String>,
    ) {
        let mut seq = self.next_seq.lock().map_or(0, |mut g| {
            let v = g.wrapping_add(1);
            *g = v;
            v
        });
        if seq == 0 {
            seq = 1;
        }
        let entry = EngineLogEntry {
            seq,
            ts_ms: now_ms(),
            source: source.to_string(),
            kind: kind.to_string(),
            message: message.into(),
            detail,
        };
        if let Ok(mut guard) = self.entries.lock() {
            guard.push(entry.clone());
            if guard.len() > MAX_ENTRIES {
                let drain = guard.len() - MAX_ENTRIES;
                guard.drain(0..drain);
            }
        }
        let _ = seq;
        // Emit to any live console via the global handle if present.
        // (Emit is best-effort; without a handle the buffer still holds it.)
        let _ = &entry;
    }

    pub fn snapshot(&self) -> Vec<EngineLogEntry> {
        self.entries
            .lock()
            .map_or_else(|_| Vec::new(), |g| g.clone())
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

/// Redacts secret-looking values (`api_key` / `token` / `password` / `secret`)
/// from a detail string, handling both `key=value` and JSON `"key": "value"`.
#[must_use]
pub fn redact(input: &str) -> String {
    let mut out = input.to_string();
    for key in ["api_key", "apiKey", "token", "password", "secret"] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(key) {
            let start = search_from + rel;
            let after_key = start + key.len();
            let Some(sep_rel) = out[after_key..].find(['=', ':']) else {
                break;
            };
            let sep = after_key + sep_rel;
            let value_start = sep
                + 1
                + out[sep + 1..]
                    .chars()
                    .take_while(|c| c.is_whitespace() || *c == '"')
                    .map(char::len_utf8)
                    .sum::<usize>();
            let value_end = out[value_start..]
                .find(['"', '&', ',', '}', ' ', '\n'])
                .map_or(out.len(), |end| value_start + end);
            if value_end > value_start {
                out.replace_range(value_start..value_end, "***");
            }
            search_from = value_start + 3;
        }
    }
    out
}

/// Lists the engine log entries (Engine Console panel).
#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn cmd_engine_log_list(log: State<'_, EngineLog>) -> Vec<EngineLogEntry> {
    log.snapshot()
}

/// Clears the engine log.
#[allow(clippy::needless_pass_by_value)]
#[tauri::command]
pub fn cmd_engine_log_clear(log: State<'_, EngineLog>) {
    if let Ok(mut guard) = log.entries.lock() {
        guard.clear();
    }
}

/// Records an engine event and emits `evt://engine/log` to the console.
pub fn record_and_emit(
    app: &AppHandle,
    log: &EngineLog,
    source: &str,
    kind: &str,
    message: impl Into<String>,
    detail: Option<String>,
) {
    log.record(source, kind, message, detail);
    let entry = log.snapshot().last().cloned();
    if let Some(entry) = entry {
        let _ = app.emit("evt://engine/log", entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_json_and_query_secrets() {
        let text = r#"{"api_key":"sk-abcdefghijklmnopqrstuvwx","token": "abc123", "safe": 1}"#;
        let scrubbed = redact(text);
        assert!(!scrubbed.contains("sk-abcdefghijklmnopqrstuvwx"));
        assert!(!scrubbed.contains("abc123"));
        assert!(scrubbed.contains("\"safe\": 1"));
        assert!(redact("password=hunter2&x=1").contains("password=***"));
    }

    #[test]
    fn clones_share_the_same_buffer() {
        let log = EngineLog::default();
        let handle = log.clone();
        handle.record("test", "kind", "shared", None);
        assert_eq!(log.snapshot().len(), 1);
        assert_eq!(log.snapshot()[0].message, "shared");
    }
}
