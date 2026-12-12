//! Background topology watcher + poll (Phase 17D, task 17.34).
//!
//! Rescans whenever the manifest or bridge directories change (debounced) and
//! on a 30 s low-priority poll, emitting `evt://topology/changed` each time so
//! every window refetches the real app list.

use notify::{RecursiveMode, Watcher};
use starship_db::Database;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use tauri::AppHandle;

use crate::ipc::commands::rescan_and_emit;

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
                Ok(Ok(_event)) => {
                    pending = true;
                    last_event = Instant::now();
                }
                Ok(Err(_err)) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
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
