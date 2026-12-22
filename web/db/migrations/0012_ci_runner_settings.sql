-- Foundation 4 CI runner configuration. No secret name or value is stored here.
ALTER TABLE workspaces
  ADD COLUMN IF NOT EXISTS ci_runner_org text,
  ADD COLUMN IF NOT EXISTS ci_runner_installation_id bigint;

CREATE TABLE IF NOT EXISTS ci_runner_orphans (
  runner_repo text NOT NULL,
  name_digest text NOT NULL CHECK (name_digest ~ '^[0-9a-f]{64}$'),
  first_orphaned_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (runner_repo, name_digest)
);

CREATE TABLE IF NOT EXISTS ci_runner_repos (
  repo_id text NOT NULL,
  runner_repo text NOT NULL,
  runner_org text NOT NULL,
  installation_id text NOT NULL,
  provisioned_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (repo_id, runner_repo)
);
