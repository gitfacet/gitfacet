-- Foundation 4 isolated CI execution metadata. Secret names, values, ciphertext and logs are never stored.
ALTER TABLE workspaces
  ADD COLUMN IF NOT EXISTS ci_monthly_minutes_limit integer NOT NULL DEFAULT 2000
  CHECK (ci_monthly_minutes_limit >= 0);

CREATE TABLE IF NOT EXISTS ci_branch_pushers (
  repo_id uuid NOT NULL REFERENCES workspace_repos(id) ON DELETE CASCADE,
  commit_sha text NOT NULL CHECK (commit_sha ~ '^[0-9a-f]{40}$'),
  pusher_identity text NOT NULL,
  pusher_sub text,
  pusher_iss text,
  pushed_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (repo_id, commit_sha)
);

CREATE TABLE IF NOT EXISTS ci_runs (
  job_id text PRIMARY KEY CHECK (job_id ~ '^[0-9A-HJKMNP-TV-Z]{26}$'),
  workspace_id uuid NOT NULL,
  repo_id uuid NOT NULL,
  trigger_event text NOT NULL CHECK (trigger_event IN ('push:main','push:branch','pull_request')),
  ref text NOT NULL,
  head_sha text NOT NULL CHECK (head_sha ~ '^[0-9a-f]{40}$'),
  job_name text NOT NULL,
  workflow_dir text NOT NULL,
  workflow_digest text NOT NULL CHECK (workflow_digest ~ '^[0-9a-f]{64}$'),
  secrets_from text,
  trigger_identity text NOT NULL,
  branch_pushers jsonb NOT NULL DEFAULT '[]'::jsonb,
  agent_identity text NOT NULL,
  runner_repo text NOT NULL CHECK (runner_repo ~ '^ci-[0-9a-f]{24}$'),
  runner_org text NOT NULL,
  runner_installation_id bigint NOT NULL,
  log_scope_folders jsonb NOT NULL DEFAULT '[]'::jsonb,
  status text NOT NULL CHECK (status IN ('queued','running','completed','skipped','refused','cancelled')),
  conclusion text CHECK (conclusion IN ('success','failure','cancelled','skipped','timed_out','refused')),
  reason text,
  github_run_id bigint,
  claim_deadline timestamptz NOT NULL,
  callback_token_hash text,
  git_token_jti text,
  timeout_minutes integer NOT NULL CHECK (timeout_minutes BETWEEN 1 AND 60),
  ci_minutes_reserved integer NOT NULL DEFAULT 0 CHECK (ci_minutes_reserved >= 0),
  ci_minutes_used integer NOT NULL DEFAULT 0 CHECK (ci_minutes_used >= 0),
  pr_number integer,
  created_at timestamptz NOT NULL DEFAULT now(),
  started_at timestamptz,
  finished_at timestamptz
);
CREATE UNIQUE INDEX IF NOT EXISTS ci_runs_runner_github_run_uidx
  ON ci_runs (runner_repo, github_run_id) WHERE github_run_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS ci_runs_repo_sha_created_idx ON ci_runs (repo_id, head_sha, created_at DESC);
CREATE INDEX IF NOT EXISTS ci_runs_workspace_created_idx ON ci_runs (workspace_id, created_at DESC);
