CREATE TABLE pull_counters (
  workspace_id uuid NOT NULL, repo_id uuid NOT NULL,
  last_number integer NOT NULL CHECK (last_number > 0),
  PRIMARY KEY (workspace_id,repo_id),
  FOREIGN KEY (repo_id,workspace_id) REFERENCES workspace_repos(id,workspace_id) ON DELETE CASCADE
);

CREATE TABLE pull_requests (
  workspace_id uuid NOT NULL, repo_id uuid NOT NULL, number integer NOT NULL CHECK (number > 0),
  opener text NOT NULL, issuer text NOT NULL, source text NOT NULL, target text NOT NULL,
  title text NOT NULL CHECK (length(title) BETWEEN 1 AND 256),
  description text NOT NULL CHECK (length(description) <= 32768),
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','closed','merged','pending')),
  revision uuid NOT NULL DEFAULT gen_random_uuid(),
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (workspace_id,repo_id,number),
  FOREIGN KEY (repo_id,workspace_id) REFERENCES workspace_repos(id,workspace_id) ON DELETE CASCADE,
  CHECK (source <> target)
);
CREATE INDEX pull_list ON pull_requests(workspace_id,repo_id,state,number DESC);

CREATE TABLE pull_revisions (
  workspace_id uuid NOT NULL, repo_id uuid NOT NULL, number integer NOT NULL,
  revision uuid NOT NULL, evidence jsonb NOT NULL, patch jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (workspace_id,repo_id,number,revision),
  FOREIGN KEY (workspace_id,repo_id,number) REFERENCES pull_requests ON DELETE CASCADE
);
ALTER TABLE pull_requests ADD CONSTRAINT current_pull_revision
 FOREIGN KEY (workspace_id,repo_id,number,revision) REFERENCES pull_revisions DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE pull_feedback (
  workspace_id uuid NOT NULL, repo_id uuid NOT NULL, number integer NOT NULL, revision uuid NOT NULL,
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(), author text NOT NULL,
  body text NOT NULL CHECK(length(body) <= 32768),
  opinion text CHECK (opinion IN ('approve','comment','request_changes')),
  path text, side text CHECK(side IN ('old','new')), line integer CHECK(line > 0),
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(path,side,line) = 0 OR (num_nonnulls(path,side,line) = 3 AND opinion IS NULL)),
  FOREIGN KEY (workspace_id,repo_id,number,revision) REFERENCES pull_revisions ON DELETE CASCADE
);
CREATE INDEX pull_thread ON pull_feedback(workspace_id,repo_id,number,created_at);

CREATE TABLE pull_attempts (
  workspace_id uuid NOT NULL, repo_id uuid NOT NULL, number integer NOT NULL, revision uuid NOT NULL,
  operation uuid NOT NULL, actor text NOT NULL,
  strategy text NOT NULL CHECK (strategy IN ('squash','rebase','merge')),
  expected text NOT NULL, intended text NOT NULL,
  outcome text NOT NULL CHECK (outcome IN ('pending','merged','refused')),
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (workspace_id,repo_id,number,operation),
  FOREIGN KEY (workspace_id,repo_id,number,revision) REFERENCES pull_revisions ON DELETE CASCADE
);
CREATE UNIQUE INDEX pull_unresolved ON pull_attempts(workspace_id,repo_id,number) WHERE outcome='pending';

CREATE TABLE check_runs (
  workspace_id uuid NOT NULL, repo_id uuid NOT NULL, number integer NOT NULL, revision uuid NOT NULL,
  producer text NOT NULL, run_key text NOT NULL, name text NOT NULL, inputs jsonb NOT NULL,
  state text NOT NULL CHECK(state IN ('queued','running','completed')),
  conclusion text CHECK(conclusion IN ('success','failure','cancelled','skipped')),
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((state='completed') = (conclusion IS NOT NULL)),
  PRIMARY KEY (workspace_id,repo_id,number,revision,producer,run_key),
  FOREIGN KEY (workspace_id,repo_id,number,revision) REFERENCES pull_revisions ON DELETE CASCADE
);
