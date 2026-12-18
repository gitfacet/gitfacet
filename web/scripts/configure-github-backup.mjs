#!/usr/bin/env node
// Explicit operator opt-in. The worker validates both private GitHub repositories
// by numeric ID before the first copy and on every subsequent attempt.
import pg from "pg";
import { BackupConfigurationError, configureBackup } from "../lib/backup-store.ts";

const [workspace, repo, installation, target, targetId, mode] = process.argv.slice(2);
if (!targetId || (mode && mode !== "--apply") || process.argv.length > 8 || !process.env.DATABASE_URL) {
  console.error("Usage: DATABASE_URL=... node scripts/configure-github-backup.mjs <workspace> <repo> <installation-id> <owner/repo> <target-id> [--apply]");
  process.exitCode = 1;
} else {
  const db = new pg.Client({ connectionString: process.env.DATABASE_URL, connectionTimeoutMillis: 10000, statement_timeout: 10000 });
  try {
    await db.connect();
    await db.query("BEGIN");
    await configureBackup(db, { workspace, repo, installationId: Number(installation), target, targetId: Number(targetId) });
    await db.query(mode === "--apply" ? "COMMIT" : "ROLLBACK");
    console.log(mode === "--apply" ? "Full main backup queued." : "Eligible. Dry run rolled back.");
  } catch (error) {
    await db.query("ROLLBACK").catch(() => {});
    console.error("Backup configuration failed:", error instanceof BackupConfigurationError ? error.message : "Database unavailable or schema mismatch");
    process.exitCode = 1;
  } finally {
    await db.end();
  }
}
