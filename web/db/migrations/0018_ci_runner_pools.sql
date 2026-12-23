-- ADR-030: external runner pools. A pool holds only the public half of its encryption key, and
-- ci_pool_secrets only ciphertext sealed to it: GitFacet can never read these values.
CREATE TABLE ci_runner_pools (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  name text NOT NULL CHECK (name ~ '^[a-z0-9][a-z0-9._-]{0,63}$'),
  labels jsonb NOT NULL CHECK (jsonb_typeof(labels) = 'array' AND jsonb_array_length(labels) BETWEEN 1 AND 32),
  encryption_key_id text,
  encryption_public_key_b64 text,
  created_by text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  disabled_at timestamptz,
  UNIQUE (id, workspace_id),
  CHECK ((encryption_key_id IS NULL) = (encryption_public_key_b64 IS NULL))
);
CREATE UNIQUE INDEX ci_runner_pools_active_name_uidx ON ci_runner_pools (workspace_id, name) WHERE disabled_at IS NULL;

CREATE TABLE ci_runner_registration_tokens (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  pool_id uuid NOT NULL,
  workspace_id uuid NOT NULL,
  token_hash text NOT NULL UNIQUE CHECK (token_hash ~ '^[0-9a-f]{64}$'),
  ephemeral_only boolean NOT NULL DEFAULT false,
  expires_at timestamptz NOT NULL,
  used_at timestamptz,
  created_by text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (pool_id, workspace_id) REFERENCES ci_runner_pools (id, workspace_id) ON DELETE CASCADE
);
CREATE INDEX ci_runner_registration_tokens_pool_idx ON ci_runner_registration_tokens (pool_id);

CREATE TABLE ci_runners (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  pool_id uuid NOT NULL,
  workspace_id uuid NOT NULL,
  name text NOT NULL,
  ephemeral boolean NOT NULL,
  labels jsonb NOT NULL DEFAULT '[]'::jsonb,
  signing_public_key_b64 text NOT NULL,
  encryption_public_key_b64 text,
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'revoked')),
  last_seen_at timestamptz,
  revoked_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (id, pool_id, workspace_id),
  CHECK ((status = 'revoked') = (revoked_at IS NOT NULL)),
  FOREIGN KEY (pool_id, workspace_id) REFERENCES ci_runner_pools (id, workspace_id) ON DELETE CASCADE
);
CREATE INDEX ci_runners_pool_idx ON ci_runners (pool_id, created_at DESC);

CREATE TABLE ci_pool_secrets (
  pool_id uuid NOT NULL,
  workspace_id uuid NOT NULL,
  repo_id uuid NOT NULL,
  folder text NOT NULL,
  name text NOT NULL CHECK (name ~ '^[A-Z][A-Z0-9_]{0,63}$'),
  key_id text NOT NULL,
  ciphertext_b64 text NOT NULL CHECK (length(ciphertext_b64) <= 90000),
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (pool_id, repo_id, folder, name),
  FOREIGN KEY (pool_id, workspace_id) REFERENCES ci_runner_pools (id, workspace_id) ON DELETE CASCADE,
  FOREIGN KEY (repo_id, workspace_id) REFERENCES workspace_repos (id, workspace_id) ON DELETE CASCADE
);
CREATE INDEX ci_pool_secrets_repo_idx ON ci_pool_secrets (repo_id);

ALTER TABLE ci_runs
  DROP CONSTRAINT ci_runs_runner_provider_check,
  DROP CONSTRAINT ci_runs_runner_repo_check,
  ADD COLUMN runner_pool_id uuid,
  ADD COLUMN runner_id uuid,
  ADD COLUMN requested_labels jsonb,
  ADD COLUMN requested_image text,
  ADD COLUMN lease_id uuid,
  ADD COLUMN lease_expires_at timestamptz;
ALTER TABLE ci_runs
  ADD CONSTRAINT ci_runs_runner_provider_check CHECK (runner_provider IN ('fly', 'github_byo', 'mock', 'pool')),
  -- A job whose labels match no pool is recorded as skipped, on 'pool-none'.
  ADD CONSTRAINT ci_runs_runner_repo_check CHECK (
    (runner_provider = 'github_byo' AND runner_repo ~ '^ci-[0-9a-f]{24}$') OR
    (runner_provider IN ('fly', 'mock') AND runner_repo ~ '^gfct-ci-[0-9a-f]{24}$') OR
    (runner_provider = 'pool' AND runner_repo ~ '^pool-([0-9a-f-]{36}|none)$')
  ),
  -- The pool is written by a second statement of the dispatch transaction, so it may be null here.
  ADD CONSTRAINT ci_runs_runner_pool_check CHECK (
    runner_pool_id IS NULL OR (runner_provider = 'pool' AND runner_repo = 'pool-' || runner_pool_id::text)
  ),
  -- The composite keys keep a run, its pool and its runner in one workspace.
  ADD CONSTRAINT ci_runs_runner_pool_fk FOREIGN KEY (runner_pool_id, workspace_id)
    REFERENCES ci_runner_pools (id, workspace_id) ON DELETE CASCADE,
  ADD CONSTRAINT ci_runs_runner_fk FOREIGN KEY (runner_id, runner_pool_id, workspace_id)
    REFERENCES ci_runners (id, pool_id, workspace_id) ON DELETE CASCADE,
  ADD CONSTRAINT ci_runs_lease_check CHECK (
    (lease_id IS NULL) = (lease_expires_at IS NULL) AND (lease_id IS NULL OR runner_id IS NOT NULL)
  );
CREATE INDEX ci_runs_pool_queue_idx ON ci_runs (runner_pool_id, created_at) WHERE status = 'queued';
CREATE INDEX ci_runs_runner_idx ON ci_runs (runner_id) WHERE runner_id IS NOT NULL;
