//! Background topology watcher + poll (Phase 17D, task 17.34).
//!
//! Rescans whenever the manifest or bridge directories change (debounced) and
//! on a 30 s low-priority poll, emitting `evt://topology/changed` each time so
//! every window refetches the real app list.

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecursiveMode, Watcher};
use starship_db::Database;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use tauri::AppHandle;

use crate::ipc::commands::rescan_and_emit;

// inotify reports OPEN when discovery reads a manifest. Counting that as a
// change would schedule another scan after every scan.
fn triggers_rescan(kind: EventKind) -> bool {
    !kind.is_access()
        || matches!(
            kind,
            EventKind::Access(AccessKind::Close(AccessMode::Write))
        )
}

/// Spawns the watcher thread. Call once during Tauri setup.
pub fn spawn(app: AppHandle, db: Database) {
    let roots = starship_mcp::DiscoveryRoots::detect();
    let mut watch_dirs: Vec<std::path::PathBuf> = roots.manifest_dirs.clone();
    watch_dirs.push(roots.bridge_dir.clone());

    let (tx, rx) = channel::<notify::Result<notify::Event>>();
    let watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    });

    std::thread::spawn(move || {
        let mut watcher = match watcher {
            Ok(watcher) => watcher,
            Err(err) => {
                tracing::warn!("topology watcher unavailable, poll-only: {err}");
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    let _ = tauri::async_runtime::block_on(rescan_and_emit(&app, &db));
                }
            }
        };

        for dir in &watch_dirs {
            if dir.is_dir() {
                let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
            }
        }

        let mut last_scan = Instant::now();
        let mut pending = false;
        let mut last_event = Instant::now();

        loop {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Ok(event)) if triggers_rescan(event.kind) => {
                    pending = true;
                    last_event = Instant::now();
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }

            // Debounce: 500 ms after the last filesystem event.
            if pending && last_event.elapsed() >= Duration::from_millis(500) {
                pending = false;
                last_scan = Instant::now();
                let _ = tauri::async_runtime::block_on(rescan_and_emit(&app, &db));
            }

            // 30 s low-priority poll.
            if last_scan.elapsed() >= Duration::from_secs(30) {
                last_scan = Instant::now();
                let _ = tauri::async_runtime::block_on(rescan_and_emit(&app, &db));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, ModifyKind, RemoveKind};

    #[test]
    fn reading_manifests_does_not_trigger_another_scan() {
        assert!(!triggers_rescan(EventKind::Access(AccessKind::Open(
            AccessMode::Any
        ))));
        assert!(!triggers_rescan(EventKind::Access(AccessKind::Read)));
        assert!(!triggers_rescan(EventKind::Access(AccessKind::Close(
            AccessMode::Read
        ))));
        assert!(triggers_rescan(EventKind::Create(CreateKind::File)));
        assert!(triggers_rescan(EventKind::Modify(ModifyKind::Any)));
        assert!(triggers_rescan(EventKind::Remove(RemoveKind::File)));
        assert!(triggers_rescan(EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
    }
}
