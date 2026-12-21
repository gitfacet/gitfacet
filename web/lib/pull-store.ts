import type { Queryable } from "./server/db.ts";

export const MAX_REPO_PULLS = 500;
export const MAX_CLOSED_PULLS = 500;
export const MAX_PULL_REVISIONS = 100;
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
};
export type NewPull = { source: string; target: string; title: string; description: string };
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
          INSERT INTO pull_requests(workspace_id,repo_id,number,issuer,opener,source,target,title,description)
          SELECT $1,$2,last_number,$3,$4,$5,$6,$7,$8 FROM allocated RETURNING number,revision`,
          [...tenant, actor.iss, actor.sub, data.source, data.target, data.title, data.description],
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
          `SELECT p.number,p.source,p.target,p.issuer,p.opener,p.state,p.revision,r.evidence,a.intended,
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
          `UPDATE pull_requests SET revision=gen_random_uuid()
          WHERE ${key} RETURNING revision`,
          args(p.number),
        );
        await save(tx, p.number, r.revision, snap);
        return r.revision as string;
      });
    },
    async list(allowed: Pull[], filter: { q: string; state?: string; before?: number }) {
      // Join both the number and authorized revision. Never search the text of
      // an unseen request, including a request that just changed revisions.
      const { rows } = await db.query(
        `WITH visible AS MATERIALIZED (
        SELECT p.number,p.source,p.target,p.opener,p.title,p.description,p.state,p.revision,p.created_at
        FROM pull_requests p JOIN unnest($3::int[],$4::uuid[]) a(number,revision) USING(number,revision)
        WHERE p.workspace_id=$1 AND p.repo_id=$2 AND ($5::text IS NULL OR state=$5)
        AND ($6::bigint IS NULL OR p.number<$6))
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
        `SELECT number,source,target,opener,title,description,state,revision,created_at
        FROM pull_requests WHERE ${key} AND revision=$4`,
        params,
      );
      if (!row) stale();
      const feedback = (
        await db.query(
          `SELECT id,author,body,opinion,path,side,line,f.created_at,f.revision,
        f.revision<>$4 AS outdated FROM pull_feedback f JOIN pull_requests p USING(workspace_id,repo_id,number)
        WHERE ${key} AND p.revision=$4 ORDER BY f.created_at,f.id`,
          params,
        )
      ).rows;
      return { ...row, feedback } as {
        number: number;
        title: string;
        description: string;
        feedback: typeof feedback;
      } & Record<string, unknown>;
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
      input: { body: string; opinion?: string; path?: string; side?: string; line?: number },
    ) {
      return locked(
        p,
        async (tx) =>
          (
            await tx.query(
              `INSERT INTO pull_feedback
        (workspace_id,repo_id,number,revision,author,body,opinion,path,side,line)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id`,
              [...args(p.number), p.revision, actor, input.body, input.opinion, input.path, input.side, input.line],
            )
          ).rows[0],
      );
    },
    async close(p: Pull) {
      return locked(p, async (tx) => {
        const row = (
          await tx.query(`UPDATE pull_requests SET state='closed' WHERE ${key} RETURNING state`, args(p.number))
        ).rows[0];
        await pruneClosed(tx, p.number);
        return row;
      });
    },
    async claim(p: Pull, actor: string, operation: string, strategy: string, intended: string) {
      await locked(p, async (tx) => {
        const res = await tx.query(
          `INSERT INTO pull_attempts
          (workspace_id,repo_id,number,revision,operation,actor,strategy,expected,intended,outcome)
          VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'pending') ON CONFLICT DO NOTHING`,
          [...args(p.number), p.revision, operation, actor, strategy, p.evidence.target, intended],
        );
        if (!res.rowCount) stale();
        await tx.query(`UPDATE pull_requests SET state='pending' WHERE ${key}`, args(p.number));
      });
    },
    async finish(p: Pull, intended: string, outcome: "merged" | "refused") {
      return db.withTransaction(async (tx) => {
        const res = await tx.query(
          `UPDATE pull_attempts SET outcome=$6 WHERE ${key} AND revision=$4 AND intended=$5 AND outcome='pending'`,
          [...args(p.number), p.revision, intended, outcome],
        );
        if (!res.rowCount) stale();
        await tx.query(`UPDATE pull_requests SET state=$4 WHERE ${key} AND state='pending'`, [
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
        WHERE ${key} AND revision=$4 ORDER BY created_at`,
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
