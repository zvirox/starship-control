-- Phase 17 task 17.42: persist how a plan was produced so that reloads via
-- cmd_plan_get_active report the real planner mode instead of a hardcoded value.
-- Existing rows were created before provenance was tracked, so they default to
-- the template planner (never claim a model produced them).
ALTER TABLE plans ADD COLUMN planner_mode TEXT NOT NULL DEFAULT 'template';
ALTER TABLE plans ADD COLUMN model_usable INTEGER NOT NULL DEFAULT 0;
