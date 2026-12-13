-- 0003 : bind Clerk machine identities to one workspace repository.
-- Rerunnable. The composite repository key prevents a machine row from crossing tenants.

DO $$ BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_id_workspace_key'
  ) THEN
    ALTER TABLE workspace_repos
      ADD CONSTRAINT workspace_repos_id_workspace_key UNIQUE (id, workspace_id);
  END IF;
END $$;

CREATE TABLE IF NOT EXISTS workspace_service_accounts (
  machine_id  text PRIMARY KEY CHECK (machine_id ~ '^mch_[A-Za-z0-9]+$'),
  workspace_id uuid NOT NULL,
  repo_id     uuid NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT workspace_service_accounts_repo_fk
    FOREIGN KEY (repo_id, workspace_id)
    REFERENCES workspace_repos (id, workspace_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS workspace_service_accounts_repo_idx
  ON workspace_service_accounts (repo_id);
