import { createHmac } from "node:crypto";
import type { Queryable } from "./server/db.ts";

export type RateScope = "oauth.address" | "oauth.client" | "access" | "pricing" | "auth"
  | "pulls.read" | "pulls.write" | "pulls.check" | "tags.read";
type Rule = { max: number; window: number }; // seconds
type Decision = { allowed: true; retryAfter: null } | { allowed: false; retryAfter: number };
const allowed = { allowed: true, retryAfter: null } as const;

export const rules = {
  "oauth.address": { max: 1_200, window: 60 },
  "oauth.client": { max: 300, window: 60 },
  "pulls.read": { max: 240, window: 60 },
  "pulls.write": { max: 60, window: 60 },
  "pulls.check": { max: 300, window: 60 },
  "tags.read": { max: 120, window: 60 },
  access: { max: 50, window: 600 },
  pricing: { max: 50, window: 3600 },
} satisfies Record<Exclude<RateScope, "auth">, Rule>;

// Better Auth resolves its route and plugin rules before calling this override.
// Keep each window and scale only the number of HTTP requests, never OTP guesses.
export const authRateLimit = {
  enabled: true,
  customRules: {
    "**": (_request: Request, { window, max }: Rule) => ({ window, max: max * 10 }),
  },
};

// One row lock serializes concurrent attempts from all replicas. Cap the count
// at max + 1 so rejected attempts cannot overflow it. Better Auth extends the
// window on successful attempts only. OAuth and public forms use fixed windows.
const consumeSQL = `
  INSERT INTO web_rate_limits AS r (bucket, hits, expires_at)
  VALUES ($1, 1, statement_timestamp() + $2 * interval '1 second')
  ON CONFLICT (bucket) DO UPDATE SET
    hits = CASE WHEN r.expires_at <= statement_timestamp() THEN 1 ELSE least(r.hits + 1, $3::int + 1) END,
    expires_at = CASE WHEN r.expires_at <= statement_timestamp() THEN EXCLUDED.expires_at
                      WHEN $4::boolean AND r.hits < $3 THEN greatest(r.expires_at, EXCLUDED.expires_at)
                      ELSE r.expires_at END
  RETURNING hits <= $3 AS allowed,
            greatest(1, ceil(extract(epoch FROM expires_at - clock_timestamp())))::int AS retry`;

export async function pruneRateLimits(db: Queryable) {
  return db.query(`DELETE FROM web_rate_limits WHERE bucket IN (
    SELECT bucket FROM web_rate_limits WHERE expires_at <= now()
    ORDER BY expires_at LIMIT 256 FOR UPDATE SKIP LOCKED
  )`);
}

/** Fail closed for new keys at capacity. Never evict a blocked caller under a spray. */
export class MemoryLimits {
  private buckets = new Map<string, { hits: number; expires: number }>();
  private nextSweep = 0;
  private capacity: number;

  constructor(capacity = 10_000) {
    this.capacity = capacity;
  }

  get size() { return this.buckets.size; }

  consume(key: string, rule: Rule, rolling: boolean, now: number): Decision {
    const current = this.buckets.get(key);
    if (!current || now >= current.expires) {
      if (!current && this.size >= this.capacity && now >= this.nextSweep) {
        this.nextSweep = now + 1000;
        for (const [k, item] of this.buckets) if (item.expires <= now) this.buckets.delete(k);
      }
      if (!current && this.size >= this.capacity) return { allowed: false, retryAfter: 1 };
      this.buckets.set(key, { hits: 1, expires: now + rule.window * 1000 });
    } else {
      if (current.hits >= rule.max) return { allowed: false, retryAfter: Math.max(1, Math.ceil((current.expires - now) / 1000)) };
      current.hits++;
      if (rolling) current.expires = now + rule.window * 1000;
    }
    return allowed;
  }
}

export function createRateLimiter(options: {
  db: Queryable;
  secret: string;
  log?: (line: string) => void;
  now?: () => number;
}) {
  const { db, secret, log = console.warn, now = Date.now } = options;
  if (!secret) throw new Error("Missing rate limit key");
  const memory = new MemoryLimits();
  let untilRetry = 0;
  let attempts = 0;

  async function consume(scope: RateScope, key: string, rule: Rule): Promise<Decision> {
    const digest = createHmac("sha256", secret).update("gitfacet:rate:v1:" + scope + "\0").update(key).digest();
    let result: Decision | undefined;
    if (now() >= untilRetry) {
      try {
        const { rows: [row] } = await db.query<{ allowed: boolean; retry: number }>(
          consumeSQL, [digest, rule.window, rule.max, scope === "auth"],
        );
        result = row.allowed ? allowed : { allowed: false, retryAfter: row.retry };
        // A separate short statement never holds locks on another caller while incrementing.
        if (++attempts % 64 === 0) void pruneRateLimits(db).catch(() => log('{"event":"rate_limit.prune_failed"}'));
      } catch {
        if (now() >= untilRetry) log('{"event":"rate_limit.local_fallback"}');
        untilRetry = now() + 5000;
      }
    }
    const decision = result ?? memory.consume(digest.toString("hex"), rule, scope === "auth", now());
    if (!decision.allowed) log(JSON.stringify({
      event: "rate_limit.denied", scope, store: result ? "postgres" : "memory", retryAfter: decision.retryAfter,
    }));
    return decision;
  }

  return {
    take: (scope: keyof typeof rules, key: string) => consume(scope, key, rules[scope]),
    auth: { consume: (key: string, rule: Rule) => consume("auth", key, rule) },
  };
}

export function tooMany(retryAfter: number, body: object = { error: "slow_down" }) {
  return Response.json(body, { status: 429, headers: {
    "Retry-After": String(retryAfter), "Cache-Control": "no-store", Pragma: "no-cache",
  } });
}

/** Keep all cookies and Better Auth's response body, including plugin errors. */
export function standardRetryAfter(response: Response) {
  if (response.status !== 429) return response;
  const headers = new Headers(response.headers);
  const seconds = Number(headers.get("retry-after") ?? headers.get("x-retry-after"));
  headers.set("Retry-After", String(Number.isFinite(seconds) && seconds > 0 ? Math.ceil(seconds) : 1));
  headers.set("Cache-Control", "no-store");
  return new Response(response.body, { status: 429, statusText: response.statusText, headers });
}
