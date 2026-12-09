-- Plan de contrôle multi-tenant : un workspace = une organisation Clerk,
-- relié à un ou plusieurs dépôts GitHub.

CREATE TABLE IF NOT EXISTS workspaces (
  id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  clerk_org_id  text NOT NULL UNIQUE,          -- org_... côté Clerk
  slug          text NOT NULL UNIQUE,          -- git.gitfacet.com/<slug>/<repo>.git
  name          text NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS workspace_repos (
  id                          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  workspace_id                uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  -- "owner/name", en minuscules (GitHub est insensible à la casse).
  github_repo                 text NOT NULL UNIQUE CHECK (github_repo = lower(github_repo) AND github_repo ~ '^[a-z0-9_.-]+/[a-z0-9_.-]+$'),
  -- Rempli quand l'App GitHub sera installée ; NULL = dépôt public, aucun jeton.
  github_app_installation_id  bigint,
  created_at                  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS workspace_repos_workspace_id_idx ON workspace_repos(workspace_id);
