-- Workspace admins can bind a managed repository to a new, empty GitHub repository.
-- NULL: bound by an operator to the repository's original (0009_github_backups.sql).
-- Otherwise the admin whose own read rights are checked again before every copy.
ALTER TABLE github_backups ADD COLUMN configured_by text;

-- Every destination an admin ever chose. It outlives the backup, the managed repository and the
-- GitHub installation, hence no foreign key: the copy still holds every restricted file, under
-- rules that no longer change, so a later sync must not start serving it.
CREATE TABLE github_backup_destinations (
  github_repo_id bigint PRIMARY KEY CHECK (github_repo_id > 0),
  created_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE github_backups DROP CONSTRAINT github_backups_last_error_check;
ALTER TABLE github_backups ADD CONSTRAINT github_backups_last_error_check
  CHECK (last_error IN ('identity', 'diverged', 'unavailable', 'access'));
