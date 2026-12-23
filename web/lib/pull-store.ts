import type { Queryable } from "./server/db.ts";

export const MAX_REPO_PULLS = 500;
export const MAX_CLOSED_PULLS = 500;
export const MAX_PULL_REVISIONS = 100;
export const MAX_PULL_REVIEWERS = 20;
const PRUNE_CLOSED_BATCH = 64;

export type PullDb = Queryable & { withTransaction<T>(fn: (tx: Queryable) => Promise<T>): Promise<T> };
export type Evidence = { base: string; head: string; target: string; images: Record<string, string[]> };
export type Patch = { path: string; diff: string }[];
export type Snapshot = { evidence: Evidence; patch: Patch; writable: boolean };
export type Pull = {
  number: number;
  source: string;
  target: string;
  opener: string;
  issuer: string;
  state: "open" | "pending" | "closed" | "merged";
  revision: string;
  history: Evidence[];
  evidence: Evidence;
  intended?: string;
  draft?: boolean;
};
export type NewPull = { source: string; target: string; title: string; description: string; draft?: boolean };
export type PullFilter = { q: string; state?: string; before?: number; author?: string; reviewer?: string; draft?: boolean };
export class PullError extends Error {
  status: number;
  retryAfter?: number;
  constructor(status = 404, code = "not_found", retryAfter?: number) {
    super(code);
    this.status = status;
    this.retryAfter = retryAfter;
  }
}
export function stale(): never {
  throw new PullError(409, "revision_conflict");
}

const key = "workspace_id=$1 AND repo_id=$2 AND number=$3";
const lockCounter = "SELECT last_number FROM pull_counters WHERE workspace_id=$1 AND repo_id=$2 FOR UPDATE";
export function pullStore(
  db: PullDb,
  workspace: string,
  repo: string,
  {
    maxPulls = MAX_REPO_PULLS,
    maxClosedPulls = MAX_CLOSED_PULLS,
    maxRevisions = MAX_PULL_REVISIONS,
  }: { maxPulls?: number; maxClosedPulls?: number; maxRevisions?: number } = {},
) {
  const tenant = [workspace, repo];
  const args = (n: number) => [...tenant, n];
  const closedRetention = Math.max(0, Math.trunc(maxClosedPulls));
  async function pruneClosed(tx: Queryable, keepNumber?: number) {
    const offset = keepNumber === undefined ? closedRetention : Math.max(0, closedRetention - 1);
    await tx.query(
      `DELETE FROM pull_requests
       WHERE workspace_id=$1 AND repo_id=$2 AND number IN (
         SELECT number FROM pull_requests
         WHERE workspace_id=$1 AND repo_id=$2 AND state IN ('closed','merged')
           AND ($4::int IS NULL OR number <> $4)
         ORDER BY number DESC OFFSET $3 LIMIT $5 FOR UPDATE SKIP LOCKED
       )`,
      [...tenant, offset, keepNumber ?? null, PRUNE_CLOSED_BATCH],
    );
  }
  async function save(tx: Queryable, n: number, revision: string, snap: Snapshot) {
    await tx.query(
      `INSERT INTO pull_revisions(workspace_id,repo_id,number,revision,evidence,patch)
      VALUES($1,$2,$3,$4,$5,$6)`,
      [...args(n), revision, snap.evidence, JSON.stringify(snap.patch)],
    );
  }
  const touch = (tx: Queryable, p: Pull) =>
    tx.query(`UPDATE pull_requests SET updated_at=now() WHERE ${key}`, args(p.number));
  // Every mutation holds the row lock of the exact open revision that was authorized.
  async function locked<T>(p: Pull, fn: (tx: Queryable) => Promise<T>) {
    return db.withTransaction(async (tx) => {
      const row = await tx.query(
        `SELECT 1 FROM pull_requests WHERE ${key} AND revision=$4 AND state='open' FOR UPDATE`,
        [...args(p.number), p.revision],
      );
      if (!row.rowCount) stale();
      return fn(tx);
    });
  }
  return {
    async create(actor: { sub: string; iss: string }, data: NewPull, snap: Snapshot) {
      return db.withTransaction(async (tx) => {
        if (!(await tx.query(lockCounter, tenant)).rowCount) {
          // Serialize first creators, then lock any counter created while we waited.
          await tx.query("SELECT 1 FROM workspace_repos WHERE workspace_id=$1 AND id=$2 FOR NO KEY UPDATE", tenant);
          await tx.query(lockCounter, tenant);
        }
        const count = await tx.query(
          "SELECT count(*)::int AS n FROM pull_requests WHERE workspace_id=$1 AND repo_id=$2 AND state IN ('open', 'pending')",
          tenant,
        );
        if (count.rows[0].n >= maxPulls) throw new PullError(409, "limit_exceeded");
        const {
          rows: [row],
        } = await tx.query(
          `WITH allocated AS (
          INSERT INTO pull_counters VALUES ($1,$2,1) ON CONFLICT (workspace_id,repo_id)
          DO UPDATE SET last_number=pull_counters.last_number+1 RETURNING last_number)
          INSERT INTO pull_requests(workspace_id,repo_id,number,issuer,opener,source,target,title,description,draft)
          SELECT $1,$2,last_number,$3,$4,$5,$6,$7,$8,$9 FROM allocated RETURNING number,revision`,
          [...tenant, actor.iss, actor.sub, data.source, data.target, data.title, data.description, data.draft ?? false],
        );
        await save(tx, row.number, row.revision, snap);
        await pruneClosed(tx);
        return row;
      });
    },
    // Never use a guessed public number to select private evidence.
    async candidates() {
      return (
        await db.query<Pull>(
          `SELECT p.number,p.source,p.target,p.issuer,p.opener,p.state,p.draft,p.revision,r.evidence,a.intended,
        (SELECT jsonb_agg(h.evidence) FROM pull_revisions h WHERE
          (h.workspace_id,h.repo_id,h.number)=(p.workspace_id,p.repo_id,p.number)) AS history
        FROM pull_requests p JOIN pull_revisions r USING(workspace_id,repo_id,number,revision)
        LEFT JOIN pull_attempts a ON (a.workspace_id,a.repo_id,a.number)=(p.workspace_id,p.repo_id,p.number) AND a.outcome='pending'
        WHERE p.workspace_id=$1 AND p.repo_id=$2 ORDER BY p.number DESC`,
          tenant,
        )
      ).rows;
    },
    async advance(p: Pull, snap: Snapshot) {
      return locked(p, async (tx) => {
        const count = await tx.query(`SELECT count(*)::int AS n FROM pull_revisions WHERE ${key}`, args(p.number));
        if (count.rows[0].n >= maxRevisions) return null;
        const {
          rows: [r],
        } = await tx.query(
          `UPDATE pull_requests SET revision=gen_random_uuid(), updated_at=now()
          WHERE ${key} RETURNING revision`,
          args(p.number),
        );
        await save(tx, p.number, r.revision, snap);
        return r.revision as string;
      });
    },
    async list(allowed: Pull[], filter: PullFilter) {
      // Join both the number and authorized revision. Never search the text of
      // an unseen request, including a request that just changed revisions.
      const { rows } = await db.query(
        `WITH visible AS MATERIALIZED (
        SELECT p.number,p.source,p.target,p.opener,p.title,p.description,p.state,p.draft,p.revision,p.created_at,p.updated_at
        FROM pull_requests p JOIN unnest($3::int[],$4::uuid[]) a(number,revision) USING(number,revision)
        WHERE p.workspace_id=$1 AND p.repo_id=$2 AND ($5::text IS NULL OR state=$5)
        AND ($6::bigint IS NULL OR p.number<$6)
        AND ($8::text IS NULL OR p.opener=$8) AND ($9::boolean IS NULL OR p.draft=$9)
        AND ($10::text IS NULL OR EXISTS(SELECT 1 FROM pull_review_requests q WHERE q.workspace_id=$1
          AND q.repo_id=$2 AND q.pr_number=p.number AND q.reviewer_identity=$10)))
        SELECT v.*, count(*) OVER ()::int AS total FROM visible v
        WHERE $7='' OR strpos(lower(title),lower($7))>0 OR strpos(lower(description),lower($7))>0
        OR EXISTS(SELECT 1 FROM pull_feedback f WHERE f.workspace_id=$1 AND f.repo_id=$2 AND f.number=v.number
          AND strpos(lower(f.body),lower($7))>0)
        ORDER BY number DESC LIMIT 30`,
        [
          ...tenant,
          allowed.map((p) => p.number),
          allowed.map((p) => p.revision),
          filter.state,
          filter.before,
          filter.q,
          filter.author,
          filter.draft,
          filter.reviewer,
        ],
      );
      const total = rows[0]?.total ?? 0;
      const items = rows.map(({ total, ...item }) => item);
      return { items, total, before: total > items.length ? items[items.length - 1].number : null };
    },
    async evidence(p: Pull, revision: string): Promise<Evidence | undefined> {
      return (
        await db.query(`SELECT evidence FROM pull_revisions WHERE ${key} AND revision=$4`, [
          ...args(p.number),
          revision,
        ])
      ).rows[0]?.evidence;
    },
    async detail(p: Pull) {
      const params = [...args(p.number), p.revision];
      const {
        rows: [row],
      } = await db.query(
        `SELECT number,source,target,opener,title,description,state,draft,revision,created_at,updated_at
        FROM pull_requests WHERE ${key} AND revision=$4`,
        params,
      );
      if (!row) stale();
      const feedback = (
        await db.query<{
          id: string;
          author: string;
          body: string;
          opinion: string | null;
          path: string | null;
          side: string | null;
          line: number | null;
          created_at: Date;
          revision: string;
          outdated: boolean;
          parent_comment_id: string | null;
          resolved_at: Date | null;
          resolved_by: string | null;
        }>(
          `SELECT id,author,body,opinion,path,side,line,f.created_at,f.revision,
        f.revision<>$4 AS outdated,f.parent_comment_id,f.resolved_at,f.resolved_by FROM pull_feedback f JOIN pull_requests p USING(workspace_id,repo_id,number)
        WHERE ${key} AND p.revision=$4 ORDER BY f.created_at,f.id`,
          params,
        )
      ).rows;
      const reviewers = (
        await db.query<{ reviewer: string; requested_by: string; requested_at: Date }>(
          `SELECT reviewer_identity AS reviewer,requested_by,requested_at FROM pull_review_requests
        WHERE workspace_id=$1 AND repo_id=$2 AND pr_number=$3 ORDER BY requested_at,reviewer_identity`,
          args(p.number),
        )
      ).rows;
      return {
        ...(row as { number: number; title: string; description: string; draft: boolean } & Record<string, unknown>),
        feedback,
        reviewers,
      };
    },
    async patch(p: Pull): Promise<Patch> {
      const {
        rows: [row],
      } = await db.query(`SELECT patch FROM pull_revisions WHERE ${key} AND revision=$4`, [
        ...args(p.number),
        p.revision,
      ]);
      return row?.patch ?? stale();
    },
    async feedback(
      p: Pull,
      actor: string,
      input: {
        body: string;
        opinion?: string;
        path?: string;
        side?: string;
        line?: number;
        parent_comment_id?: string;
      },
    ) {
      return locked(p, async (tx) => {
        let parent: string | undefined;
        if (input.parent_comment_id) {
          // Threads have one level: a reply to a reply joins the same root.
          const { rows } = await tx.query(
            `SELECT COALESCE(parent_comment_id,id) AS root FROM pull_feedback WHERE ${key} AND id=$4 AND opinion IS NULL`,
            [...args(p.number), input.parent_comment_id],
          );
          if (!rows.length) throw new PullError();
          parent = rows[0].root;
        }
        const { rows } = await tx.query(
          `INSERT INTO pull_feedback
        (workspace_id,repo_id,number,revision,author,body,opinion,path,side,line,parent_comment_id)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING id`,
          [
            ...args(p.number),
            p.revision,
            actor,
            input.body,
            input.opinion,
            input.path,
            input.side,
            input.line,
            parent,
          ],
        );
        await touch(tx, p);
        return rows[0];
      });
    },
    /** Only the root of an inline thread carries the resolution. */
    async resolve(p: Pull, comment: string, actor: string, resolved: boolean) {
      return locked(p, async (tx) => {
        const { rows } = await tx.query(
          `UPDATE pull_feedback SET
          resolved_at=CASE WHEN $5 THEN COALESCE(resolved_at,now()) END,
          resolved_by=CASE WHEN $5 THEN COALESCE(resolved_by,$6) END
          WHERE ${key} AND id=$4 AND parent_comment_id IS NULL AND path IS NOT NULL
          RETURNING id,resolved_at,resolved_by`,
          [...args(p.number), comment, resolved, actor],
        );
        if (!rows.length) throw new PullError();
        await touch(tx, p);
        return rows[0];
      });
    },
    async edit(p: Pull, input: { title?: string; description?: string }) {
      return locked(
        p,
        async (tx) =>
          (
            await tx.query(
              `UPDATE pull_requests SET title=COALESCE($4,title), description=COALESCE($5,description), updated_at=now()
          WHERE ${key} RETURNING number,title,description,updated_at`,
              [...args(p.number), input.title, input.description],
            )
          ).rows[0],
      );
    },
    async setDraft(p: Pull, draft: boolean) {
      return locked(
        p,
        async (tx) =>
          (
            await tx.query(`UPDATE pull_requests SET draft=$4, updated_at=now() WHERE ${key} RETURNING number,draft`, [
              ...args(p.number),
              draft,
            ])
          ).rows[0],
      );
    },
    async requestReviewer(p: Pull, reviewer: string, actor: string) {
      return locked(p, async (tx) => {
        const { rows } = await tx.query<{ reviewer_identity: string }>(
          "SELECT reviewer_identity FROM pull_review_requests WHERE workspace_id=$1 AND repo_id=$2 AND pr_number=$3",
          args(p.number),
        );
        if (!rows.some((row) => row.reviewer_identity === reviewer)) {
          if (rows.length >= MAX_PULL_REVIEWERS) throw new PullError(409, "limit_exceeded");
          await tx.query(
            `INSERT INTO pull_review_requests(workspace_id,repo_id,pr_number,reviewer_identity,requested_by)
            VALUES ($1,$2,$3,$4,$5)`,
            [...args(p.number), reviewer, actor],
          );
          await touch(tx, p);
        }
        return { reviewer, requested: true };
      });
    },
    async removeReviewer(p: Pull, reviewer: string) {
      return locked(p, async (tx) => {
        const { rowCount } = await tx.query(
          `DELETE FROM pull_review_requests
          WHERE workspace_id=$1 AND repo_id=$2 AND pr_number=$3 AND reviewer_identity=$4`,
          [...args(p.number), reviewer],
        );
        if (!rowCount) throw new PullError();
        await touch(tx, p);
        return { reviewer, requested: false };
      });
    },
    async close(p: Pull) {
      return locked(p, async (tx) => {
        const row = (
          await tx.query(`UPDATE pull_requests SET state='closed', updated_at=now() WHERE ${key} RETURNING state`, args(p.number))
        ).rows[0];
        await pruneClosed(tx, p.number);
        return row;
      });
    },
    async claim(p: Pull, actor: string, operation: string, strategy: string, intended: string) {
      await locked(p, async (tx) => {
        // The pull request may have become a draft since it was authorized.
        const { rows } = await tx.query<{ draft: boolean }>(`SELECT draft FROM pull_requests WHERE ${key}`, args(p.number));
        if (rows[0].draft) throw new PullError(409, "draft_pr");
        const res = await tx.query(
          `INSERT INTO pull_attempts
          (workspace_id,repo_id,number,revision,operation,actor,strategy,expected,intended,outcome)
          VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'pending') ON CONFLICT DO NOTHING`,
          [...args(p.number), p.revision, operation, actor, strategy, p.evidence.target, intended],
        );
        if (!res.rowCount) stale();
        await tx.query(`UPDATE pull_requests SET state='pending', updated_at=now() WHERE ${key}`, args(p.number));
      });
    },
    async finish(p: Pull, intended: string, outcome: "merged" | "refused") {
      return db.withTransaction(async (tx) => {
        const res = await tx.query(
          `UPDATE pull_attempts SET outcome=$6 WHERE ${key} AND revision=$4 AND intended=$5 AND outcome='pending'`,
          [...args(p.number), p.revision, intended, outcome],
        );
        if (!res.rowCount) stale();
        await tx.query(`UPDATE pull_requests SET state=$4, updated_at=now() WHERE ${key} AND state='pending'`, [
          ...args(p.number),
          outcome === "merged" ? "merged" : "open",
        ]);
        if (outcome === "merged") await pruneClosed(tx, p.number);
      });
    },
    async runs(p: Pull) {
      return (
        await db.query(
          `SELECT inputs,name,state,conclusion,created_at FROM check_runs
        WHERE ${key} AND revision=$4 ORDER BY created_at,producer,run_key`,
          [...args(p.number), p.revision],
        )
      ).rows;
    },
    async record(
      p: Pull,
      run: { producer: string; key: string; name: string; inputs: Evidence; state: string; conclusion?: string },
    ) {
      const write = async (tx: Queryable) => {
        const result = await tx.query(
          `INSERT INTO check_runs(workspace_id,repo_id,number,revision,producer,run_key,name,inputs,state,conclusion)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
        ON CONFLICT (workspace_id,repo_id,number,revision,producer,run_key) DO UPDATE
        SET state=excluded.state,conclusion=excluded.conclusion
        WHERE check_runs.inputs=excluded.inputs AND check_runs.name=excluded.name AND
          (check_runs.state='queued' OR (check_runs.state='running' AND excluded.state<>'queued')
          OR (check_runs.state=excluded.state AND check_runs.conclusion IS NOT DISTINCT FROM excluded.conclusion))`,
          [...args(p.number), p.revision, run.producer, run.key, run.name, run.inputs, run.state, run.conclusion],
        );
        if (!result.rowCount) stale();
      };
      // A completion can arrive after a new revision. Dispatch must still
      // hold the open revision lock at the time its authorization is recorded.
      return run.state === "completed" ? write(db) : locked(p, write);
    },
  };
}
