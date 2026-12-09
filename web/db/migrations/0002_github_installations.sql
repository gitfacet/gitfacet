-- 0002 : installations de la GitHub App et rattachement des dépôts.
-- Rejouable. Le lanceur (db/migrate.mjs) l'exécute dans une transaction.
-- Contient aussi les contraintes du lot E6 (SEC-24.3, SEC-24.4) : 0001 n'est pas modifié.

-- 1. workspaces : une ligne par organisation Clerk (table créée en 0001).
ALTER TABLE workspaces
  ADD COLUMN IF NOT EXISTS updated_at timestamptz NOT NULL DEFAULT now();

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspaces_id_org_key') THEN
    ALTER TABLE workspaces ADD CONSTRAINT workspaces_id_org_key UNIQUE (id, clerk_org_id);
  END IF;
  -- SEC-24.4 : un slug ne peut pas imiter une route de la passerelle ou du site.
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspaces_slug_check') THEN
    ALTER TABLE workspaces ADD CONSTRAINT workspaces_slug_check
      CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,38}$'
             AND slug NOT IN ('api', 'healthz', 'ready', 'well-known', 'admin', 'login', 'static', 'git', 'www'));
  END IF;
END $$;

-- 2. github_installations : une installation de la GitHub App sur un compte GitHub,
--    rattachée à une seule organisation Clerk.
CREATE TABLE IF NOT EXISTS github_installations (
  installation_id           bigint PRIMARY KEY CHECK (installation_id > 0),
  workspace_id              uuid   NOT NULL,
  clerk_org_id              text   NOT NULL,
  account_id                bigint NOT NULL,
  account_login             text   NOT NULL
    CHECK (account_login = lower(account_login) AND account_login ~ '^[a-z0-9][a-z0-9_-]{0,38}$'),
  account_type              text   NOT NULL CHECK (account_type IN ('Organization', 'User')),
  repository_selection      text   NOT NULL CHECK (repository_selection IN ('all', 'selected')),
  html_url                  text   NOT NULL,
  installed_by_user_id      text   NOT NULL CHECK (installed_by_user_id ~ '^user_[A-Za-z0-9]+$'),
  installed_by_github_id    bigint NOT NULL,
  installed_by_github_login text   NOT NULL,
  status                    text   NOT NULL DEFAULT 'active'
    CHECK (status IN ('active', 'suspended', 'deleted')),
  last_synced_at            timestamptz,
  last_sync_error           text,
  created_at                timestamptz NOT NULL DEFAULT now(),
  updated_at                timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT github_installations_workspace_fk
    FOREIGN KEY (workspace_id, clerk_org_id)
    REFERENCES workspaces (id, clerk_org_id) ON DELETE CASCADE,
  CONSTRAINT github_installations_id_workspace_key UNIQUE (installation_id, workspace_id)
);

CREATE INDEX IF NOT EXISTS github_installations_workspace_idx
  ON github_installations (workspace_id);

-- Un compte GitHub n'a qu'une installation vivante de l'application.
CREATE UNIQUE INDEX IF NOT EXISTS github_installations_account_live_key
  ON github_installations (account_id) WHERE status <> 'deleted';

-- 3. workspace_repos : un dépôt GitHub exposé par GitFacet (table créée en 0001).
ALTER TABLE workspace_repos
  ADD COLUMN IF NOT EXISTS github_repo_id bigint,
  ADD COLUMN IF NOT EXISTS default_branch text    NOT NULL DEFAULT 'main',
  ADD COLUMN IF NOT EXISTS private        boolean NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS enabled        boolean NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS updated_at     timestamptz NOT NULL DEFAULT now();

-- Les lignes d'avant la GitHub App n'ont aucune installation connue : on les désactive, sans les supprimer.
UPDATE workspace_repos r
   SET enabled = false, github_app_installation_id = NULL
 WHERE NOT EXISTS (SELECT 1 FROM github_installations i
                    WHERE i.installation_id = r.github_app_installation_id);

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_branch_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_branch_check
      CHECK (default_branch ~ '^[A-Za-z0-9][A-Za-z0-9._/-]{0,254}$' AND default_branch !~ '\.\.');
  END IF;
  -- SEC-24.3 : aucun segment « . » ou « .. », aucun segment caché, pas de suffixe .git, 140 caractères au plus.
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_github_repo_segments_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_github_repo_segments_check
      CHECK (github_repo !~ '(^|/)\.{1,2}(/|$)'
             AND github_repo !~ '(^|/)\.'
             AND github_repo !~ '\.git(/|$)'
             AND length(github_repo) <= 140);
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_installation_fk') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_installation_fk
      FOREIGN KEY (github_app_installation_id, workspace_id)
      REFERENCES github_installations (installation_id, workspace_id) ON DELETE CASCADE;
  END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS workspace_repos_github_repo_id_key
  ON workspace_repos (github_repo_id) WHERE github_repo_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS workspace_repos_installation_idx
  ON workspace_repos (github_app_installation_id);

-- 4. Livraisons de webhook déjà traitées (GitHub peut renvoyer la même).
CREATE TABLE IF NOT EXISTS github_webhook_deliveries (
  delivery_id     text PRIMARY KEY,
  event           text NOT NULL,
  action          text,
  installation_id bigint,
  received_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS github_webhook_deliveries_received_idx
  ON github_webhook_deliveries (received_at);
