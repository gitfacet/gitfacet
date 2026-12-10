#!/usr/bin/env node
// Postgres migration runner: node db/migrate.mjs
// - session lock pg_advisory_lock (only one container migrates at a time);
// - schema_migrations table (version, SHA-256 checksum, timestamp);
// - already-applied file modified later -> exits with error, nothing changed;
// - each new file is applied inside a transaction.
// GITFACET_MIGRATE_ON_START=0 skips migration (useful on container startup).
import path from "node:path";
import { fileURLToPath } from "node:url";
import pg from "pg";
import { migrate } from "./migrate-lib.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

async function main() {
  if (process.argv.includes("--on-start") && process.env.GITFACET_MIGRATE_ON_START === "0") {
    console.log("migrations: skipped (GITFACET_MIGRATE_ON_START=0)");
    return;
  }
  const url = process.env.DATABASE_URL;
  if (!url) throw new Error("DATABASE_URL is missing");
  const client = new pg.Client({ connectionString: url, connectionTimeoutMillis: 10_000 });
  await client.connect();
  try {
    await migrate(client, process.env.GITFACET_MIGRATIONS_DIR || path.join(here, "migrations"));
  } finally {
    await client.end();
  }
}

main().catch((err) => {
  // Never print the database URL (it contains the password): message only.
  console.error(`migrations: ${err.message}`);
  process.exit(1);
});
