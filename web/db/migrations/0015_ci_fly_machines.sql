-- Existing runs were dispatched to Actions. Preserve their claim and log routing.
ALTER TABLE ci_runs
  DROP CONSTRAINT ci_runs_runner_repo_check,
  ADD COLUMN runner_provider text NOT NULL DEFAULT 'fly'
    CHECK (runner_provider IN ('fly', 'github_byo', 'mock')),
  ADD COLUMN runner_machine_id text;
UPDATE ci_runs SET runner_provider = 'github_byo';
ALTER TABLE ci_runs ADD CONSTRAINT ci_runs_runner_repo_check CHECK (
  (runner_provider = 'github_byo' AND runner_repo ~ '^ci-[0-9a-f]{24}$') OR
  (runner_provider IN ('fly', 'mock') AND runner_repo ~ '^gfct-ci-[0-9a-f]{24}$')
);
CREATE UNIQUE INDEX ci_runs_runner_machine_uidx ON ci_runs (runner_repo, runner_machine_id)
  WHERE runner_machine_id IS NOT NULL;

CREATE TABLE ci_run_logs (
  job_id text PRIMARY KEY REFERENCES ci_runs(job_id) ON DELETE CASCADE,
  body bytea NOT NULL CHECK (octet_length(body) <= 1048576),
  expires_at timestamptz NOT NULL DEFAULT now() + interval '7 days'
);
CREATE INDEX ci_run_logs_expiry_idx ON ci_run_logs (expires_at);

ALTER TABLE ci_runner_repos
  ADD COLUMN IF NOT EXISTS secrets_version bigint CHECK (secrets_version IS NULL OR secrets_version >= 0);
