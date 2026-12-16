#!/usr/bin/env node
// Bootstrap a GitFacet admin in an environment that has none yet (invite-only beta).
//
//   DATABASE_URL=... APP_URL=https://gitfacet.com node scripts/enroll.mjs founder@gitfacet.com [note]
//
// Writes one enrollment (as /admin does) and prints its link. Whoever opens it with that email
// creates an account and a workspace. Set GITFACET_ADMIN_ORG_ID to that workspace's organization id:
// its owners and admins are then the GitFacet admins, who enroll every other client from /admin.
// No email is sent: hand the link over yourself.
import { randomBytes } from "node:crypto";
import pg from "pg";

const ENROLLMENT_DAYS = 14; // keep in step with lib/enrollment.ts

async function main() {
  const [email, note = ""] = process.argv.slice(2);
  if (!email || !/^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/.test(email)) throw new Error("usage: node scripts/enroll.mjs <email> [note]");
  const url = process.env.DATABASE_URL;
  if (!url) throw new Error("DATABASE_URL is missing");
  const appUrl = (process.env.APP_URL || process.env.BETTER_AUTH_URL || "http://localhost:3100").replace(/\/+$/, "");
  const client = new pg.Client({ connectionString: url, connectionTimeoutMillis: 10_000 });
  await client.connect();
  try {
    const id = randomBytes(24).toString("base64url");
    await client.query(
      `INSERT INTO workspace_enrollments (id, email, note, invited_by, expires_at)
       VALUES ($1, $2, $3, 'scripts/enroll.mjs', now() + make_interval(days => $4))`,
      [id, email.trim().toLowerCase(), note, ENROLLMENT_DAYS],
    );
    console.log(`Enrollment for ${email.trim().toLowerCase()}, valid ${ENROLLMENT_DAYS} days:\n${appUrl}/enroll/${id}`);
  } finally {
    await client.end();
  }
}

main().catch((err) => {
  // Never print the database URL (it contains the password): message only.
  console.error(`enroll: ${err.message}`);
  process.exit(1);
});
