use rusqlite::Connection;
use starship_core::CoreError;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::{info, warn};

pub mod apps;
pub mod audit;
pub mod discovery;
pub mod events;
pub mod health;
pub mod infer;
pub mod models;
pub mod plans;
pub mod schema;
pub mod tool_stats;
pub mod trust;

pub use apps::AppRecord;
pub use audit::{AuditRecord, NewAuditEntry};
pub use discovery::DiscoveredModelRecord;
pub use events::{MissionEventRecord, MissionHistorySummary, NewMissionEvent};
pub use health::{HealthAlertRecord, HealthRollupRecord};
pub use infer::InferMetricRecord;
pub use models::SecretString;
pub use plans::{PlanRecord, PlanStepRecord};
pub use tool_stats::ToolStatsRecord;

const INITIAL_MIGRATION: &str = include_str!("migrations/0001_initial.sql");
const MIGRATION_0002: &str = include_str!("migrations/0002_tamper_evident_audit_log.sql");
const MIGRATION_0003: &str = include_str!("migrations/0003_event_sourced_run_log.sql");
const MIGRATION_0004: &str = include_str!("migrations/0004_tool_stats.sql");
const MIGRATION_0005: &str = include_str!("migrations/0005_health_rollups.sql");
const MIGRATION_0006: &str = include_str!("migrations/0006_mission_health_summary.sql");
const MIGRATION_0007: &str = include_str!("migrations/0007_infer_metrics.sql");
const MIGRATION_0008: &str = include_str!("migrations/0008_remote_only_seed.sql");
const MIGRATION_0009: &str = include_str!("migrations/0009_model_discovery.sql");
const MIGRATION_0010: &str = include_str!("migrations/0010_provider_headers.sql");
const MIGRATION_0011: &str = include_str!("migrations/0011_app_trust.sql");
const MIGRATION_0012: &str = include_str!("migrations/0012_plan_provenance.sql");
const MIGRATION_0013: &str = include_str!("migrations/0013_provider_test_result.sql");
const CURRENT_SCHEMA_VERSION: u32 = 13;

#[derive(Debug, Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    db_path: Option<PathBuf>,
}

impl Database {
    /// Opens or creates the SQLite database at the standard XDG path:
    /// `$XDG_DATA_HOME/starship-control/library.db`.
    /// Sets strict permissions (0700 dir, 0600 file) and runs migrations.
    pub fn open_default() -> Result<Self, CoreError> {
        let base_dir = dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("starship-control");

        if !base_dir.exists() {
            fs::create_dir_all(&base_dir).map_err(|e| {
                CoreError::db(
                    "db.init_failed",
                    false,
                    format!("Failed to create data directory: {e}"),
                    None,
                )
            })?;
            // Set 0700 directory permissions
            let _ = fs::set_permissions(&base_dir, fs::Permissions::from_mode(0o700));
        }

        let db_path = base_dir.join("library.db");
        Self::open_path(db_path)
    }

    /// Opens or creates a SQLite database at a custom path (useful for testing or custom configs).
    pub fn open_path<P: AsRef<Path>>(path: P) -> Result<Self, CoreError> {
        let path_buf = path.as_ref().to_path_buf();
        if let Some(parent) = path_buf.parent()
            && !parent.exists()
        {
            fs::create_dir_all(parent).map_err(|e| {
                CoreError::db(
                    "db.init_failed",
                    false,
                    format!("Failed to create directory {}: {e}", parent.display()),
                    None,
                )
            })?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }

        let conn = Connection::open(&path_buf).map_err(|e| {
            CoreError::db(
                "db.open_failed",
                false,
                format!("Failed to open database at {}: {e}", path_buf.display()),
                None,
            )
        })?;

        // Set 0600 permissions on the created SQLite database file
        let _ = fs::set_permissions(&path_buf, fs::Permissions::from_mode(0o600));

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: Some(path_buf),
        };

        db.configure_pragmas()?;
        db.run_migrations()?;

        Ok(db)
    }

    /// Creates an in-memory database instance (ideal for automated test isolation).
    pub fn open_in_memory() -> Result<Self, CoreError> {
        let conn = Connection::open_in_memory().map_err(|e| {
            CoreError::db(
                "db.open_failed",
                false,
                format!("Failed to open in-memory database: {e}"),
                None,
            )
        })?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: None,
        };

        db.configure_pragmas()?;
        db.run_migrations()?;

        Ok(db)
    }

    /// Returns the database file path, if file-backed.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// Configures SQLite pragmas strictly according to DATABASE.md §1:
    /// WAL mode, foreign keys enabled, busy timeout 5000ms.
    fn configure_pragmas(&self) -> Result<(), CoreError> {
        let conn = self.conn.lock().map_err(|_| {
            CoreError::db("db.lock_poisoned", false, "Database lock poisoned", None)
        })?;

        // If in-memory, WAL is not supported (returns error or no-op), but for file-backed it sets WAL
        if self.db_path.is_some() {
            let _ = conn.execute_batch("PRAGMA journal_mode = WAL;");
        }

        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| {
            CoreError::db(
                "db.pragma_failed",
                false,
                format!("Failed to configure SQLite pragmas: {e}"),
                None,
            )
        })?;

        Ok(())
    }

    /// Executes versioned migrations using `PRAGMA user_version`.
    pub fn run_migrations(&self) -> Result<(), CoreError> {
        let conn = self.conn.lock().map_err(|_| {
            CoreError::db("db.lock_poisoned", false, "Database lock poisoned", None)
        })?;

        let current_version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|e| {
                CoreError::db(
                    "db.read_failed",
                    false,
                    format!("Failed to query PRAGMA user_version: {e}"),
                    None,
                )
            })?;

        if current_version < 1 {
            info!(target: "starship_db", "Applying migration 0001_initial.sql");
            conn.execute_batch(INITIAL_MIGRATION).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0001: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 1;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 1: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 2 {
            info!(target: "starship_db", "Applying migration 0002_tamper_evident_audit_log.sql");
            conn.execute_batch(MIGRATION_0002).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0002: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 2;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 2: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 3 {
            info!(target: "starship_db", "Applying migration 0003_event_sourced_run_log.sql");
            conn.execute_batch(MIGRATION_0003).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0003: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 3;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 3: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 4 {
            info!(target: "starship_db", "Applying migration 0004_tool_stats.sql");
            conn.execute_batch(MIGRATION_0004).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0004: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 4;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 4: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 5 {
            info!(target: "starship_db", "Applying migration 0005_health_rollups.sql");
            conn.execute_batch(MIGRATION_0005).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0005: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 5;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 5: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 6 {
            info!(target: "starship_db", "Applying migration 0006_mission_health_summary.sql");
            conn.execute_batch(MIGRATION_0006).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0006: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 6;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 6: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 7 {
            info!(target: "starship_db", "Applying migration 0007_infer_metrics.sql");
            conn.execute_batch(MIGRATION_0007).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0007: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 7;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 7: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 8 {
            info!(target: "starship_db", "Applying migration 0008_remote_only_seed.sql");
            conn.execute_batch(MIGRATION_0008).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0008: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 8;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 8: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 9 {
            info!(target: "starship_db", "Applying migration 0009_model_discovery.sql");
            conn.execute_batch(MIGRATION_0009).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0009: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 9;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 9: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 10 {
            info!(target: "starship_db", "Applying migration 0010_provider_headers.sql");
            conn.execute_batch(MIGRATION_0010).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0010: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 10;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 10: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 11 {
            info!(target: "starship_db", "Applying migration 0011_app_trust.sql");
            conn.execute_batch(MIGRATION_0011).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0011: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 11;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 11: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 12 {
            info!(target: "starship_db", "Applying migration 0012_plan_provenance.sql");
            conn.execute_batch(MIGRATION_0012).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0012: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 12;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 12: {e}"),
                        None,
                    )
                })?;
        }

        if current_version < 13 {
            info!(target: "starship_db", "Applying migration 0013_provider_test_result.sql");
            conn.execute_batch(MIGRATION_0013).map_err(|e| {
                CoreError::db(
                    "db.migration_failed",
                    false,
                    format!("Failed to execute migration 0013: {e}"),
                    None,
                )
            })?;

            conn.execute_batch("PRAGMA user_version = 13;")
                .map_err(|e| {
                    CoreError::db(
                        "db.migration_failed",
                        false,
                        format!("Failed to set user_version to 13: {e}"),
                        None,
                    )
                })?;
        }

        if current_version > CURRENT_SCHEMA_VERSION {
            warn!(
                target: "starship_db",
                "Database schema version {current_version} is newer than binary version {CURRENT_SCHEMA_VERSION}"
            );
        }

        Ok(())
    }

    /// Access the raw connection for transaction or query execution.
    pub fn with_conn<F, T>(&self, f: F) -> Result<T, CoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, rusqlite::Error>,
    {
        let mut conn = self.conn.lock().map_err(|_| {
            CoreError::db("db.lock_poisoned", false, "Database lock poisoned", None)
        })?;
        f(&mut conn).map_err(|e| {
            CoreError::db(
                "db.query_failed",
                false,
                format!("Database query failed: {e}"),
                None,
            )
        })
    }
}
