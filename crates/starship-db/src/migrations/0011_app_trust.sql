-- Phase 17D task 17.35: trust-on-first-use store for sub-application binaries.
-- First sight of a binary records {app_id, binary_path, sha256}; any later change
-- to the binary (hash mismatch) or path requires re-approval before spawn.
CREATE TABLE IF NOT EXISTS app_trust (
    app_id       TEXT PRIMARY KEY,
    binary_path  TEXT NOT NULL,
    sha256       TEXT NOT NULL,
    trusted_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);