//! Rotating structured logging on disk (PLAN.md task 0.5).
//!
//! Logs go to `$XDG_STATE_HOME/starship-control/starship.log.<UTC-date>`
//! (falling back to `~/.local/state/...`), one file per UTC day, and are
//! also mirrored to stdout so `cargo run`/terminal use stays unchanged.
//! Files older than [`RETENTION_DAYS`] are pruned at startup. Implemented
//! with `std` only — no new dependency (`tracing-appender` stays out).

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing_subscriber::fmt::MakeWriter;

pub const RETENTION_DAYS: i64 = 14;

/// `$XDG_STATE_HOME/starship-control` or `~/.local/state/starship-control`.
#[must_use]
pub fn log_dir() -> PathBuf {
    if let Ok(state) = std::env::var("XDG_STATE_HOME")
        && !state.is_empty()
    {
        return PathBuf::from(state).join("starship-control");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local/state/starship-control")
}

/// Civil `(year, month, day)` for `days` since 1970-01-01 (UTC).
/// Howard Hinnant's `civil_from_days` algorithm; pure and unit-tested.
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (
        if month <= 2 { y + 1 } else { y },
        u32::try_from(month).unwrap_or_default(),
        u32::try_from(day).unwrap_or_default(),
    )
}

fn today_string() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs() / 86_400).unwrap_or(0));
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since epoch for a `YYYY-MM-DD` string (inverse of `civil_from_days`
/// composition in `today_string`); returns None for malformed names.
fn days_from_name(name: &str) -> Option<i64> {
    let date = name.strip_prefix("starship.log.")?;
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // civil_from_days/days_from_civil (Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Deletes `starship.log.*` files older than `RETENTION_DAYS` relative to
/// `today_days`. Best effort: unreadable dirs/files are skipped.
fn prune_old_logs(dir: &std::path::Path, today_days: i64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(days) = days_from_name(name)
            && today_days - days > RETENTION_DAYS
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

struct DailyFileWriter {
    dir: PathBuf,
    current_date: String,
    file: Option<File>,
}

impl DailyFileWriter {
    fn new(dir: PathBuf) -> Self {
        let days = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs() / 86_400).unwrap_or(0));
        prune_old_logs(&dir, days);
        Self {
            dir,
            current_date: String::new(),
            file: None,
        }
    }

    fn ensure_file(&mut self, today: &str) -> io::Result<&mut File> {
        if self.file.is_none() || self.current_date != today {
            std::fs::create_dir_all(&self.dir)?;
            let path = self.dir.join(format!("starship.log.{today}"));
            self.file = Some(OpenOptions::new().create(true).append(true).open(path)?);
            self.current_date = today.to_string();
        }
        match self.file.as_mut() {
            Some(f) => Ok(f),
            None => Err(io::Error::other("log file not opened")),
        }
    }
}

/// Cloneable `MakeWriter` teeing each record to today's file and stdout.
#[derive(Clone)]
pub struct DailyLogWriter {
    inner: Arc<Mutex<DailyFileWriter>>,
}

impl DailyLogWriter {
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self {
            inner: Arc::new(Mutex::new(DailyFileWriter::new(dir))),
        }
    }
}

pub struct DailyLogGuard {
    inner: Arc<Mutex<DailyFileWriter>>,
}

impl Write for DailyLogGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let today = today_string();
        let mut stdout = io::stdout();
        let _ = stdout.write_all(buf);
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| io::Error::other("log writer lock poisoned"))?;
        guard.ensure_file(&today)?.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

impl<'a> MakeWriter<'a> for DailyLogWriter {
    type Writer = DailyLogGuard;

    fn make_writer(&'a self) -> Self::Writer {
        DailyLogGuard {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// Installs the rotating disk + stdout tracing subscriber. Falls back to
/// stdout-only formatting if the log directory cannot be created.
pub fn init() {
    let dir = log_dir();
    let writer = DailyLogWriter::new(dir);
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "starship_control=debug,starship_core=debug,starship_db=debug,starship_infer=debug,info".into()
            }),
        )
        .with_writer(writer)
        .with_ansi(false)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_are_correct() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29)); // leap day
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
        assert_eq!(days_from_name("starship.log.1970-01-01"), Some(0));
        assert_eq!(days_from_name("starship.log.2000-02-29"), Some(11_016));
        assert_eq!(days_from_name("other.txt"), None);
        assert_eq!(days_from_name("starship.log.2026-13-40"), None);
    }

    #[test]
    fn writer_appends_and_rolls_by_date() {
        let dir = std::env::temp_dir().join(format!("starship-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = DailyFileWriter {
            dir: dir.clone(),
            current_date: String::new(),
            file: None,
        };
        state
            .ensure_file("2026-12-04")
            .expect("open day 1")
            .write_all(b"first\n")
            .expect("write");
        state
            .ensure_file("2026-12-04")
            .expect("same file")
            .write_all(b"second\n")
            .expect("write");
        state
            .ensure_file("2026-12-05")
            .expect("roll forward")
            .write_all(b"next day\n")
            .expect("write");
        drop(state);

        let day1 = tmp_read(&dir, "starship.log.2026-12-04");
        let day2 = tmp_read(&dir, "starship.log.2026-12-05");
        assert_eq!(day1, "first\nsecond\n");
        assert_eq!(day2, "next day\n");

        // Pruning keeps files within retention and drops older ones.
        let today = days_from_name("starship.log.2026-12-05").expect("parse");
        std::fs::write(dir.join("starship.log.2026-01-01"), b"old").expect("seed old");
        prune_old_logs(&dir, today);
        assert!(!dir.join("starship.log.2026-01-01").exists());
        assert!(dir.join("starship.log.2026-12-04").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tmp_read(dir: &std::path::Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).expect("read log")
    }
}
