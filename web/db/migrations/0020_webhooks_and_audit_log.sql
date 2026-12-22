-- Outbound webhooks and the workspace security audit log (ADR-032).

CREATE TABLE workspace_webhooks (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  -- NULL: every repository of the workspace.
  repo_id uuid,
  url text NOT NULL CHECK (length(url) <= 2048),
  -- AES-256-GCM envelope. The plaintext is shown once, at creation, and never stored.
  secret_ciphertext text NOT NULL,
  -- Service account whose read rights bound what this webhook may announce.
  as_identity text NOT NULL CHECK (as_identity ~ '^agent-'),
  events jsonb NOT NULL CHECK (jsonb_typeof(events) = 'array'),
  enabled boolean NOT NULL DEFAULT true,
  created_by text NOT NULL,
  -- Admin who last configured the webhook. Their own read rights bound deliveries too, so an
  -- admin cannot use a service account to learn about folders they cannot read themselves.
  authorized_by text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (id, workspace_id),
  FOREIGN KEY (repo_id, workspace_id) REFERENCES workspace_repos(id, workspace_id) ON DELETE CASCADE
);
CREATE INDEX workspace_webhooks_workspace_idx ON workspace_webhooks (workspace_id, created_at);

CREATE TABLE webhook_deliveries (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  webhook_id uuid NOT NULL,
  workspace_id uuid NOT NULL,
  event text NOT NULL,
  -- Value of X-GitFacet-Delivery. A redelivery keeps it, so receivers can deduplicate.
  delivery_id uuid NOT NULL,
  payload jsonb NOT NULL,
  status text NOT NULL CHECK (status IN ('success', 'failed')),
  http_status integer,
  error text,
  attempted_at timestamptz NOT NULL DEFAULT now(),
  duration_ms integer NOT NULL DEFAULT 0,
  FOREIGN KEY (webhook_id, workspace_id) REFERENCES workspace_webhooks(id, workspace_id) ON DELETE CASCADE
);
-- Serves the history page and the "keep the latest 100" pruning.
CREATE INDEX webhook_deliveries_retention_idx ON webhook_deliveries (webhook_id, attempted_at DESC, id DESC);

-- No foreign key to workspaces on purpose: the trail outlives the workspace, and a cascade would
-- be refused by the trigger below.
CREATE TABLE workspace_audit_events (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  workspace_id uuid NOT NULL,
  actor_id text NOT NULL,
  actor_type text NOT NULL CHECK (actor_type IN ('user', 'service', 'system')),
  action text NOT NULL,
  resource_type text NOT NULL,
  resource_id text,
  metadata jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(metadata) = 'object'),
  ip_hash text,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX workspace_audit_events_page_idx ON workspace_audit_events (workspace_id, created_at DESC, id DESC);

CREATE FUNCTION workspace_audit_events_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'workspace_audit_events is append-only' USING ERRCODE = '42501';
END;
$$;
CREATE TRIGGER workspace_audit_events_no_rewrite
  BEFORE UPDATE OR DELETE ON workspace_audit_events
  FOR EACH ROW EXECUTE FUNCTION workspace_audit_events_append_only();
CREATE TRIGGER workspace_audit_events_no_truncate
  BEFORE TRUNCATE ON workspace_audit_events
  FOR EACH STATEMENT EXECUTE FUNCTION workspace_audit_events_append_only();
