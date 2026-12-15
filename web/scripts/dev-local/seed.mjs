// Seeds the local database with fixtures.mjs: people (with a password), the workspace, its
// GitHub installation and repositories. Run by setup.sh, on a freshly migrated database.
import pg from "pg";
import { hashPassword } from "better-auth/crypto";
import { INSTALLATION, PASSWORD, PEOPLE, REPOS, WORKSPACE } from "./fixtures.mjs";

const client = new pg.Client({ connectionString: process.env.DATABASE_URL });
await client.connect();
const q = (sql, params) => client.query(sql, params);

try {
  await q("BEGIN");
  const hash = await hashPassword(PASSWORD);
  const now = new Date();
  for (const p of PEOPLE) {
    await q(`INSERT INTO "user" (id, name, email, "emailVerified") VALUES ($1, $2, $3, true)`, [p.id, p.name, p.email]);
    await q(
      `INSERT INTO "account" (id, "accountId", "providerId", "userId", password, "updatedAt") VALUES ($1, $2, 'credential', $2, $3, $4)`,
      [`acc_${p.id}`, p.id, hash, now],
    );
  }
  await q(`INSERT INTO "organization" (id, name, slug, "createdAt") VALUES ($1, $2, $3, $4)`, [WORKSPACE.orgId, WORKSPACE.name, WORKSPACE.slug, now]);
  for (const p of PEOPLE) {
    await q(`INSERT INTO "member" (id, "organizationId", "userId", role, "createdAt") VALUES ($1, $2, $3, $4, $5)`, [
      `mem_${p.id}`,
      WORKSPACE.orgId,
      p.id,
      p.role,
      now,
    ]);
  }
  const {
    rows: [ws],
  } = await q(`INSERT INTO workspaces (org_id, slug, name) VALUES ($1, $2, $3) RETURNING id`, [WORKSPACE.orgId, WORKSPACE.slug, WORKSPACE.name]);
  const owner = PEOPLE.find((p) => p.role === "owner");
  await q(
    `INSERT INTO github_installations (installation_id, workspace_id, org_id, account_id, account_login, account_type,
       repository_selection, html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login, status, last_synced_at)
     VALUES ($1, $2, $3, $4, $5, 'Organization', 'selected', $6, $7, 1, 'ada', 'active', now())`,
    [INSTALLATION.id, ws.id, WORKSPACE.orgId, INSTALLATION.accountId, INSTALLATION.login, `http://127.0.0.1:18090/web/installations/${INSTALLATION.id}`, owner.id],
  );
  for (const [full, r] of Object.entries(REPOS)) {
    await q(
      `INSERT INTO workspace_repos (workspace_id, github_repo, github_app_installation_id, github_repo_id, default_branch, private, enabled)
       VALUES ($1, $2, $3, $4, 'main', true, $5)`,
      [ws.id, full, INSTALLATION.id, r.id, r.enabled],
    );
  }
  await q("COMMIT");
  console.log(`seeded workspace /${WORKSPACE.slug}: ${PEOPLE.length} people, ${Object.keys(REPOS).length} repositories`);
} catch (err) {
  await q("ROLLBACK");
  throw err;
} finally {
  await client.end();
}
