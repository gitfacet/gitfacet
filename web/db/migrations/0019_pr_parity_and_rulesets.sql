-- Pull request collaboration: drafts, requested reviewers, threaded and resolvable discussions.
-- Every default keeps existing rows and existing merge protections unchanged.
ALTER TABLE pull_requests ADD COLUMN IF NOT EXISTS draft boolean NOT NULL DEFAULT false;
ALTER TABLE pull_requests ADD COLUMN IF NOT EXISTS updated_at timestamptz;
UPDATE pull_requests SET updated_at = created_at WHERE updated_at IS NULL;
ALTER TABLE pull_requests ALTER COLUMN updated_at SET DEFAULT now(), ALTER COLUMN updated_at SET NOT NULL;

-- reviewer_identity and requested_by hold the same user IDs as pull_requests.opener.
CREATE TABLE IF NOT EXISTS pull_review_requests (
  workspace_id uuid NOT NULL,
  repo_id uuid NOT NULL,
  pr_number integer NOT NULL,
  reviewer_identity text NOT NULL,
  requested_by text NOT NULL,
  requested_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (repo_id, pr_number, reviewer_identity),
  FOREIGN KEY (workspace_id, repo_id, pr_number) REFERENCES pull_requests(workspace_id, repo_id, number) ON DELETE CASCADE
);

-- pull_feedback stores both comments (no opinion) and reviews (with an opinion).
ALTER TABLE pull_feedback
  ADD COLUMN IF NOT EXISTS parent_comment_id uuid REFERENCES pull_feedback(id) ON DELETE CASCADE,
  ADD COLUMN IF NOT EXISTS resolved_at timestamptz,
  ADD COLUMN IF NOT EXISTS resolved_by text;
CREATE INDEX IF NOT EXISTS pull_feedback_replies ON pull_feedback(parent_comment_id) WHERE parent_comment_id IS NOT NULL;

ALTER TABLE pull_merge_protections
  ADD COLUMN IF NOT EXISTS required_approvals integer NOT NULL DEFAULT 0 CHECK (required_approvals BETWEEN 0 AND 5),
  ADD COLUMN IF NOT EXISTS require_resolved_threads boolean NOT NULL DEFAULT false,
  ADD COLUMN IF NOT EXISTS required_checks jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(required_checks) = 'array'),
  ADD COLUMN IF NOT EXISTS require_pull_request_on_default_branch boolean NOT NULL DEFAULT false;
