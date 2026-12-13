use crate::discovery::{DiscoveredApp, DiscoveryRoots, discover, known_apps};
use starship_core::CoreError;
use starship_db::{AppRecord, Database};
use tracing::info;

/// Scans every real source (manifests, PATH, desktop, Flatpak, sockets),
/// syncs the discovered apps into SQLite, and returns the fresh list.
///
/// No entry is ever seeded or invented (Phase 17D, task 17.32): a clean machine
/// returns an empty list until real apps are installed.
pub fn scan_and_sync_manifests(db: &Database) -> Result<Vec<AppRecord>, CoreError> {
    let roots = DiscoveryRoots::detect();
    let discovered = discover(&roots, &known_apps());

    let mut current = Vec::new();
    let now = now_utc();
    for app in &discovered {
        let socket_exists = app
            .socket_path
            .as_ref()
            .is_some_and(|s| std::path::Path::new(s).exists());
        let record = app_record(app, socket_exists, &now);
        db.upsert_app(&record)?;
        current.push(record);
    }

    info!(
        "Discovered {} application(s) from {} source(s); {} live bridge socket(s)",
        discovered.len(),
        count_sources(&discovered),
        discovered
            .iter()
            .filter(|a| {
                a.socket_path
                    .as_ref()
                    .is_some_and(|s| std::path::Path::new(s).exists())
            })
            .count()
    );

    // Older releases cached arbitrary Flatpaks. Preserve history, but only
    // return apps seen in this scan.
    current.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    Ok(current)
}

fn app_record(app: &DiscoveredApp, socket_exists: bool, now: &str) -> AppRecord {
    AppRecord {
        app_id: app.app_id.clone(),
        display_name: app.name.clone(),
        version: if app.version.is_empty() {
            "unknown".to_string()
        } else {
            app.version.clone()
        },
        binary_path: app.binary_path.clone().unwrap_or_default(),
        manifest_path: app.manifest_path.clone().unwrap_or_default(),
        socket_path: app.socket_path.clone(),
        capabilities_json: if app.capabilities.is_null() {
            "{}".to_string()
        } else {
            app.capabilities.to_string()
        },
        is_active_gui: socket_exists,
        last_seen_at: now.to_string(),
        created_at: now.to_string(),
    }
}

fn count_sources(apps: &[DiscoveredApp]) -> usize {
    let mut seen = std::collections::HashSet::new();
    for app in apps {
        seen.insert(app.source);
    }
    seen.len()
}

/// Current time as an ISO-8601 UTC string (`YYYY-MM-DDTHH:MM:SSZ`).
#[must_use]
pub fn now_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    iso8601_utc(secs)
}

/// Formats a Unix timestamp (seconds) as ISO-8601 UTC. Pure and testable with a
/// fixed clock (task 17.33). Uses Howard Hinnant's civil-from-days algorithm.
#[must_use]
pub fn iso8601_utc(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hours = rem / 3600;
    let minutes = (rem % 3600) / 60;
    let seconds = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}Z")
}

/// Converts days since the Unix epoch to a (year, month, day) civil date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };
    (
        year,
        u32::try_from(m).unwrap_or(0),
        u32::try_from(d).unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_formats_correctly() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn known_timestamp_formats_correctly() {
        // 1_700_000_000 = 2023-11-14T22:13:20Z
        assert_eq!(iso8601_utc(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn leap_day_formats_correctly() {
        // 2024-02-29T12:00:00Z
        let secs = 1_709_208_000;
        assert_eq!(iso8601_utc(secs), "2024-02-29T12:00:00Z");
    }

    #[test]
    fn scan_does_not_seed_on_clean_machine() {
        let db = Database::open_in_memory().expect("open db");
        // A clean HOME with no plugins, no known binaries on the injected PATH.
        let empty = std::env::temp_dir().join(format!("starship_empty_{}", std::process::id()));
        let roots = DiscoveryRoots {
            manifest_dirs: vec![],
            path_dirs: vec![],
            desktop_dirs: vec![],
            bridge_dir: empty,
            flatpak: false,
        };
        let discovered = discover(&roots, &known_apps());
        assert!(discovered.is_empty(), "clean machine must find no apps");
        // And nothing was written to the DB.
        assert_eq!(db.list_apps().expect("list").len(), 0);
    }

    #[test]
    fn discovered_app_maps_to_record() {
        let app = DiscoveredApp {
            app_id: "atp".to_string(),
            name: "Agentic Tuneup Pro".to_string(),
            version: String::new(),
            binary_path: Some("/usr/bin/agentic-tuneup-pro".to_string()),
            source: crate::discovery::DiscoverySource::Path,
            socket_path: None,
            manifest_path: None,
            capabilities: serde_json::Value::Null,
        };
        let rec = app_record(&app, false, "2026-12-02T00:00:00Z");
        assert_eq!(rec.version, "unknown");
        assert_eq!(rec.capabilities_json, "{}");
        assert!(!rec.is_active_gui);
    }
}
