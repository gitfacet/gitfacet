-- 0004 : client credentials for service accounts (OAuth 2.0 client credentials grant).
-- Rerunnable. Each service account gets a public client ID; its secrets are stored as SHA-256
-- hashes only, and go away with the account.

ALTER TABLE workspace_service_accounts ADD COLUMN IF NOT EXISTS client_id text;

UPDATE workspace_service_accounts
   SET client_id = 'gfc_' || replace(gen_random_uuid()::text, '-', '')
 WHERE client_id IS NULL;

ALTER TABLE workspace_service_accounts ALTER COLUMN client_id SET NOT NULL;
ALTER TABLE workspace_service_accounts
  ALTER COLUMN client_id SET DEFAULT 'gfc_' || replace(gen_random_uuid()::text, '-', '');

DO $$ BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'workspace_service_accounts_client_id_key'
  ) THEN
    ALTER TABLE workspace_service_accounts
      ADD CONSTRAINT workspace_service_accounts_client_id_key UNIQUE (client_id);
  END IF;
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'workspace_service_accounts_client_id_check'
  ) THEN
    ALTER TABLE workspace_service_accounts
      ADD CONSTRAINT workspace_service_accounts_client_id_check CHECK (client_id ~ '^gfc_[a-f0-9]{32}$');
  END IF;
END $$;

CREATE TABLE IF NOT EXISTS workspace_service_account_secrets (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  machine_id   text NOT NULL REFERENCES workspace_service_accounts (machine_id) ON DELETE CASCADE,
  name         text NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
  secret_hash  text NOT NULL UNIQUE CHECK (secret_hash ~ '^[a-f0-9]{64}$'),
  created_by   text NOT NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  last_used_at timestamptz
);

CREATE INDEX IF NOT EXISTS workspace_service_account_secrets_machine_idx
  ON workspace_service_account_secrets (machine_id);
