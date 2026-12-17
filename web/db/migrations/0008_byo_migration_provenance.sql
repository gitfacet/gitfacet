-- Preserve legacy BYO GitHub repository ID on rows promoted to managed storage
-- so subsequent BYO installation syncs do not resurrect duplicate BYO rows.
-- Re-runnable and additive.
ALTER TABLE workspace_repos
  ADD COLUMN IF NOT EXISTS migrated_from_github_repo_id bigint;

DO $$ BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_migrated_from_check'
  ) THEN
    ALTER TABLE workspace_repos
      ADD CONSTRAINT workspace_repos_migrated_from_check CHECK (
        migrated_from_github_repo_id IS NULL
        OR (storage_provider = 'managed_github' AND migrated_from_github_repo_id > 0)
      );
  END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS workspace_repos_migrated_from_github_repo_id_key
  ON workspace_repos (migrated_from_github_repo_id)
  WHERE migrated_from_github_repo_id IS NOT NULL;
