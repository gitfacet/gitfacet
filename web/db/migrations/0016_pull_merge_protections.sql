CREATE TABLE pull_merge_protections (
  workspace_id uuid NOT NULL,
  repo_id uuid NOT NULL,
  enabled boolean NOT NULL DEFAULT false,
  protected_paths jsonb NOT NULL,
  require_third_party_approval boolean NOT NULL DEFAULT true,
  require_green_ci boolean NOT NULL DEFAULT true,
  updated_at timestamptz NOT NULL DEFAULT now(),
  updated_by text,
  PRIMARY KEY (workspace_id, repo_id),
  FOREIGN KEY (repo_id, workspace_id) REFERENCES workspace_repos(id, workspace_id) ON DELETE CASCADE
);
