// Postgres migration runner logic, separated so it can be tested without Postgres.
import { createHash } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";

/** Postgres session lock key (pg_advisory_lock): two containers never migrate at the same time. */
export const LOCK_KEY = 7243019011;

export const CREATE_TABLE = `CREATE TABLE IF NOT EXISTS schema_migrations (
  version    text PRIMARY KEY,
  checksum   text NOT NULL,
  applied_at timestamptz NOT NULL DEFAULT now()
)`;

export function sha256(text) {
  return createHash("sha256").update(text, "utf8").digest("hex");
}

/** `*.sql` files in the directory, sorted by name, with their checksum. */
export async function readMigrations(dir) {
  const names = (await readdir(dir)).filter((n) => n.endsWith(".sql")).sort();
  const out = [];
  for (const name of names) {
    const sql = await readFile(path.join(dir, name), "utf8");
    out.push({ version: name.replace(/\.sql$/, ""), sql, checksum: sha256(sql) });
  }
  return out;
}

/**
 * Compares files against already applied migrations.
 * A mismatched checksum aborts before any write occurs.
 */
export function plan(files, applied) {
  const known = new Map(applied.map((r) => [r.version, r.checksum]));
  for (const f of files) {
    const sum = known.get(f.version);
    if (sum !== undefined && sum !== f.checksum) {
      throw new Error(`migration ${f.version} modified after being applied (checksum mismatch): aborting, nothing applied`);
    }
  }
  return files.filter((f) => !known.has(f.version));
}

/**
 * Applies pending migrations. `client` exposes `query(text, params)` (pg.Client).
 * Returns the list of applied versions.
 */
export async function migrate(client, dir, log = console.log) {
  await client.query("SELECT pg_advisory_lock($1)", [LOCK_KEY]);
  try {
    await client.query(CREATE_TABLE);
    const { rows } = await client.query("SELECT version, checksum FROM schema_migrations ORDER BY version");
    const pending = plan(await readMigrations(dir), rows);
    for (const m of pending) {
      await client.query("BEGIN");
      try {
        await client.query(m.sql);
        await client.query("INSERT INTO schema_migrations (version, checksum) VALUES ($1, $2)", [m.version, m.checksum]);
        await client.query("COMMIT");
      } catch (err) {
        await client.query("ROLLBACK");
        throw new Error(`migration ${m.version} failed: ${err.message}`);
      }
      log(`migration applied: ${m.version}`);
    }
    if (pending.length === 0) log("migrations: database up to date");
    return pending.map((m) => m.version);
  } finally {
    await client.query("SELECT pg_advisory_unlock($1)", [LOCK_KEY]).catch(() => {});
  }
}
