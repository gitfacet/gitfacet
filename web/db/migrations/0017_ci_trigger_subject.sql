-- Recheck the initiating subject's current gateway permissions at claim time.
-- Older jobs lack a verified subject and must be dispatched again.
ALTER TABLE ci_runs ADD COLUMN IF NOT EXISTS trigger_subject text;
