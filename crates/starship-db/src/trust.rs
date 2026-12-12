//! Trust-on-first-use (TOFU) store for sub-application binaries (task 17.35).
//!
//! First sight of a binary records `{app_id, binary_path, sha256}`. A later
//! change to the path or the binary hash requires re-approval before spawn.

use crate::Database;
use rusqlite::params;
use starship_core::CoreError;

/// A trusted sub-application binary.
#[derive(Debug, Clone)]
pub struct AppTrustRecord {
    pub app_id: String,
    pub binary_path: String,
    pub sha256: String,
    pub trusted_at: String,
}

impl Database {
    /// Records (or updates) trust for an app's binary after the user approves it.
    pub fn trust_app(
        &self,
        app_id: &str,
        binary_path: &str,
        sha256: &str,
    ) -> Result<(), CoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO app_trust (app_id, binary_path, sha256, trusted_at)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
                 ON CONFLICT(app_id) DO UPDATE SET
                     binary_path = excluded.binary_path,
                     sha256 = excluded.sha256,
                     trusted_at = excluded.trusted_at",
                params![app_id, binary_path, sha256],
            )?;
            Ok(())
        })
    }

    /// Returns the trust record for an app, if any.
    pub fn get_app_trust(&self, app_id: &str) -> Result<Option<AppTrustRecord>, CoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT app_id, binary_path, sha256, trusted_at FROM app_trust WHERE app_id = ?1",
            )?;
            let mut rows = stmt.query(params![app_id])?;
            if let Some(row) = rows.next()? {
                Ok(Some(AppTrustRecord {
                    app_id: row.get(0)?,
                    binary_path: row.get(1)?,
                    sha256: row.get(2)?,
                    trusted_at: row.get(3)?,
                }))
            } else {
                Ok(None)
            }
        })
    }

    /// True only when a record exists and both the path and the binary hash match.
    #[must_use]
    pub fn is_app_trusted(&self, app_id: &str, binary_path: &str, sha256: &str) -> bool {
        self.get_app_trust(app_id).is_ok_and(|record| {
            record.is_some_and(|r| r.binary_path == binary_path && r.sha256 == sha256)
        })
    }

    /// Removes trust for an app (forces re-approval on next sight).
    pub fn revoke_app_trust(&self, app_id: &str) -> Result<(), CoreError> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM app_trust WHERE app_id = ?1", params![app_id])?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_is_recorded_and_checked() {
        let db = Database::open_in_memory().expect("open db");
        assert!(!db.is_app_trusted("atp", "/usr/bin/atp", "abc"));
        db.trust_app("atp", "/usr/bin/atp", "abc").expect("trust");
        assert!(db.is_app_trusted("atp", "/usr/bin/atp", "abc"));
        // Hash change invalidates trust.
        assert!(!db.is_app_trusted("atp", "/usr/bin/atp", "def"));
        // Path change invalidates trust.
        assert!(!db.is_app_trusted("atp", "/opt/atp", "abc"));
        let rec = db.get_app_trust("atp").expect("get").expect("some");
        assert_eq!(rec.sha256, "abc");
        db.revoke_app_trust("atp").expect("revoke");
        assert!(db.get_app_trust("atp").expect("get").is_none());
    }
}
