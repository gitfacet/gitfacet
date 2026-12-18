-- Backups are explicit and outbound only. A migration or a linked installation
-- alone never authorizes exporting a workspace's complete history.
ALTER TABLE github_installations ADD COLUMN backup_only boolean NOT NULL DEFAULT false;

CREATE TABLE github_backups (
  workspace_id uuid NOT NULL,
  repo_id uuid PRIMARY KEY,
  installation_id bigint NOT NULL,
  target_repo_id bigint NOT NULL UNIQUE CHECK (target_repo_id > 0),
  target_repo text NOT NULL CHECK (target_repo = lower(target_repo) AND target_repo ~ '^[a-z0-9_-]+/[a-z0-9_.-]+$'),
  next_run_at timestamptz NOT NULL DEFAULT now(),
  lease_id uuid,
  lease_until timestamptz,
  last_checked_at timestamptz,
  last_success_at timestamptz,
  last_sha text CHECK (last_sha ~ '^[0-9a-f]{40}$'),
  last_error text CHECK (last_error IN ('identity', 'diverged', 'unavailable')),
  FOREIGN KEY (repo_id, workspace_id) REFERENCES workspace_repos (id, workspace_id) ON DELETE CASCADE,
  FOREIGN KEY (installation_id, workspace_id) REFERENCES github_installations (installation_id, workspace_id) ON DELETE CASCADE
);

CREATE INDEX github_backups_due ON github_backups (next_run_at);
CREATE INDEX github_backups_installation ON github_backups (installation_id);
