// Run only on the disposable Postgres database in test-migrations.sh.
import assert from "node:assert/strict";
import pg from "pg";
import { createRateLimiter, pruneRateLimits } from "../lib/rate-limit.ts";

if (new URL(process.env.DATABASE_URL).hostname !== "127.0.0.1") throw new Error("Local test database required");
const clients = [0, 1].map(() => new pg.Client({ connectionString: process.env.DATABASE_URL }));
try {
  await Promise.all(clients.map(client => client.connect()));
  const logs = [];
  const [first, second] = clients.map(db => createRateLimiter({ db, secret: "fixture", log: line => logs.push(line) }));
  const db = clients[0];
  const key = "192.0.2.4";
  const burst = async (limiter) => {
    const attempts = [];
    for (let i = 0; i < 30; i++) attempts.push(await limiter.take("access", key));
    return attempts;
  };
  const results = (await Promise.all([burst(first), burst(second)])).flat();
  assert.equal(results.filter(x => x.allowed).length, 50);
  assert.ok(results.filter(x => !x.allowed).every(x => x.retryAfter > 0 && x.retryAfter <= 600));
  const { rows } = await db.query("SELECT bucket, hits FROM web_rate_limits");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].bucket.length, 32);
  assert.equal(rows[0].hits, 51);
  assert.equal((await second.take("pricing", key)).allowed, true);
  assert.equal((await second.take("access", "192.0.2.5")).allowed, true);
  await db.query("UPDATE web_rate_limits SET expires_at = now() - interval '1 second' WHERE bucket = $1", [rows[0].bucket]);
  assert.equal((await first.take("access", key)).allowed, true);
  assert.equal((await db.query("SELECT hits FROM web_rate_limits WHERE bucket = $1", [rows[0].bucket])).rows[0].hits, 1);
  const authKey = key + "|/sign-in/email";
  const rule = { window: 10, max: 2 };
  assert.equal((await first.auth.consume(authKey, rule)).allowed, true);
  await db.query("UPDATE web_rate_limits SET expires_at = now() + interval '2 seconds' WHERE expires_at < now() + interval '1 minute'");
  assert.equal((await second.auth.consume(authKey, rule)).allowed, true);
  const denied = await first.auth.consume(authKey, rule);
  assert.equal(denied.allowed, false);
  assert.ok(denied.retryAfter >= 9 && denied.retryAfter <= 10);
  assert.doesNotMatch(logs.join(""), /192\.0|fixture|local_fallback|sign-in/);
  await db.query(`INSERT INTO web_rate_limits (bucket, hits, expires_at)
    SELECT decode(md5(n::text) || md5(n::text), 'hex'), 1, now() - interval '1 second' FROM generate_series(1,270) n`);
  assert.equal((await pruneRateLimits(db)).rowCount, 256);
  assert.equal((await pruneRateLimits(db)).rowCount, 14);
  assert.equal((await db.query("SELECT count(*)::int AS n FROM web_rate_limits")).rows[0].n, 4);
  console.log("OK: shared limits across two connections, key isolation, reset, rolling expiry and bounded pruning");
} finally {
  await Promise.all(clients.map(client => client.end()));
}
