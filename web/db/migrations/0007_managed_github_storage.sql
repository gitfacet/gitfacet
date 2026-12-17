-- Managed GitHub Storage metadata. Re-runnable and additive.
ALTER TABLE workspace_repos
  ADD COLUMN IF NOT EXISTS storage_provider text NOT NULL DEFAULT 'byo_github',
  ADD COLUMN IF NOT EXISTS repo_slug text,
  ADD COLUMN IF NOT EXISTS storage_org text,
  ADD COLUMN IF NOT EXISTS storage_installation_id bigint,
  ADD COLUMN IF NOT EXISTS storage_repo_name text,
  ADD COLUMN IF NOT EXISTS storage_repo_id bigint,
  ADD COLUMN IF NOT EXISTS provisioning_state text NOT NULL DEFAULT 'ready',
  ADD COLUMN IF NOT EXISTS provisioning_error text;

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_storage_provider_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_storage_provider_check CHECK (storage_provider IN ('byo_github', 'managed_github'));
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_provisioning_state_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_provisioning_state_check CHECK (provisioning_state IN ('provisioning', 'ready', 'failed'));
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_storage_shape_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_storage_shape_check CHECK (
      (storage_provider = 'byo_github' AND repo_slug IS NULL AND storage_org IS NULL AND storage_installation_id IS NULL AND storage_repo_name IS NULL AND storage_repo_id IS NULL AND provisioning_state = 'ready' AND provisioning_error IS NULL)
      OR
      (storage_provider = 'managed_github' AND github_app_installation_id IS NULL AND private = true AND repo_slug IS NOT NULL AND repo_slug = lower(repo_slug) AND repo_slug ~ '^[a-z0-9][a-z0-9._-]{0,99}$' AND repo_slug NOT IN ('settings', 'integrations', 'gh', 'mcp') AND repo_slug !~ '\.\.' AND repo_slug !~ '\.git$' AND storage_org IS NOT NULL AND storage_org = lower(storage_org) AND storage_org ~ '^[a-z0-9][a-z0-9_-]{0,38}$' AND storage_installation_id IS NOT NULL AND storage_installation_id > 0 AND storage_repo_name IS NOT NULL AND storage_repo_name ~ '^r-[0-9a-hjkmnp-tv-z]{26}$' AND github_repo = storage_org || '/' || storage_repo_name AND (provisioning_state <> 'ready' OR (storage_repo_id IS NOT NULL AND storage_repo_id > 0 AND github_repo_id = storage_repo_id)) AND (storage_repo_id IS NULL OR storage_repo_id > 0) AND (provisioning_state = 'failed' OR provisioning_error IS NULL))
  );
  END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS workspace_repos_managed_slug_key ON workspace_repos (workspace_id, repo_slug) WHERE storage_provider = 'managed_github';
CREATE UNIQUE INDEX IF NOT EXISTS workspace_repos_storage_repo_id_key ON workspace_repos (storage_repo_id) WHERE storage_repo_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS workspace_repos_storage_installation_idx ON workspace_repos (storage_installation_id) WHERE storage_provider = 'managed_github';
CREATE INDEX IF NOT EXISTS workspace_repos_provisioning_idx ON workspace_repos (workspace_id, provisioning_state) WHERE storage_provider = 'managed_github';
