-- Invite-only beta: a GitFacet admin enrolls a client by email. The enrollment lets that person
-- create an account and one workspace. It is used up when the workspace is created.

CREATE TABLE IF NOT EXISTS workspace_enrollments (
  id               text PRIMARY KEY,                 -- random, part of the emailed link
  email            text NOT NULL,
  note             text NOT NULL DEFAULT '',         -- admin-side context (company, deal...)
  invited_by       text NOT NULL,                    -- email of the GitFacet admin
  created_at       timestamptz NOT NULL DEFAULT now(),
  expires_at       timestamptz NOT NULL,
  revoked_at       timestamptz,
  used_at          timestamptz,
  organization_id  text                              -- workspace created with it
);

CREATE INDEX IF NOT EXISTS workspace_enrollments_email_idx ON workspace_enrollments (lower(email));
