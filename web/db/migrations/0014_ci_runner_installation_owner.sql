-- Both manual and OAuth connections claim an installation in one atomic update.
CREATE UNIQUE INDEX IF NOT EXISTS workspaces_ci_runner_installation_uidx
  ON workspaces (ci_runner_installation_id)
  WHERE ci_runner_installation_id IS NOT NULL;
