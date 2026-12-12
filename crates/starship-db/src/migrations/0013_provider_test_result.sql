-- Phase 17 task 17.52: persist the outcome of the last provider connection
-- test so the header/status UI can show a truthful ✓/✗ (NULL = never tested).
ALTER TABLE provider_configs ADD COLUMN last_test_ok INTEGER NULL;
ALTER TABLE provider_configs ADD COLUMN last_test_at TEXT NULL;
