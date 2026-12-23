-- Workspace admins can bind a managed repository to a new, empty GitHub repository.
-- NULL: bound by an operator to the repository's original (0009_github_backups.sql).
-- Otherwise the admin whose own read rights are checked again before every copy.
ALTER TABLE github_backups ADD COLUMN configured_by text;

ALTER TABLE github_backups DROP CONSTRAINT github_backups_last_error_check;
ALTER TABLE github_backups ADD CONSTRAINT github_backups_last_error_check
  CHECK (last_error IN ('identity', 'diverged', 'unavailable', 'access'));
