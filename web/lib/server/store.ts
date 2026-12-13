import "server-only";
import type { InstallationRow, RepoRecord, Store, WorkspaceRow } from "@/lib/store";
import type { RepoRow } from "@/lib/repo-token";
import { query, withTransaction, type Queryable } from "./db";

type Row = Record<string, unknown>;

const instCols = `installation_id, workspace_id, clerk_org_id, account_id, account_login, account_type,
  repository_selection, html_url, status, last_synced_at, last_sync_error`;
const repoCols = `id, workspace_id, github_app_installation_id, github_repo, github_repo_id, default_branch, private, enabled`;

const toInst = (r: Row): InstallationRow => ({
  installationId: Number(r.installation_id),
  workspaceId: String(r.workspace_id),
  clerkOrgId: String(r.clerk_org_id),
  accountId: Number(r.account_id),
  accountLogin: String(r.account_login),
  accountType: r.account_type as InstallationRow["accountType"],
  repositorySelection: r.repository_selection as InstallationRow["repositorySelection"],
  htmlUrl: String(r.html_url),
  status: r.status as InstallationRow["status"],
  lastSyncedAt: r.last_synced_at ? new Date(r.last_synced_at as string).toISOString() : null,
  lastSyncError: (r.last_sync_error as string | null) ?? null,
});

const toRepo = (r: Row): RepoRecord => ({
  id: String(r.id),
  workspaceId: String(r.workspace_id),
  installationId: Number(r.github_app_installation_id),
  githubRepo: String(r.github_repo),
  githubRepoId: Number(r.github_repo_id),
  defaultBranch: String(r.default_branch),
  private: Boolean(r.private),
  enabled: Boolean(r.enabled),
});

const toWs = (r: Row): WorkspaceRow => ({ id: String(r.id), clerkOrgId: String(r.clerk_org_id), slug: String(r.slug), name: String(r.name) });

function makeStore(db: Queryable, inTx: boolean): Store {
  const q = async (text: string, params: unknown[] = []) => (await db.query(text, params)).rows as Row[];
  const store: Store = {
    async withTransaction(fn) {
      if (inTx) return fn(store);
      return withTransaction((client) => fn(makeStore(client, true)));
    },

    async getWorkspaceByOrg(clerkOrgId) {
      const [r] = await q(`SELECT id, clerk_org_id, slug, name FROM workspaces WHERE clerk_org_id = $1`, [clerkOrgId]);
      return r ? toWs(r) : null;
    },

    async getWorkspaceBySlug(slug) {
      const [r] = await q(`SELECT id, clerk_org_id, slug, name FROM workspaces WHERE slug = $1`, [slug.toLowerCase()]);
      return r ? toWs(r) : null;
    },

    async upsertWorkspace(clerkOrgId, slug, name) {
      const existing = await store.getWorkspaceByOrg(clerkOrgId);
      if (existing) {
        const [r] = await q(`UPDATE workspaces SET name = $2, updated_at = now() WHERE id = $1 RETURNING id, clerk_org_id, slug, name`, [existing.id, name]);
        return toWs(r);
      }
      // Free slug: append a suffix on collision.
      for (let i = 0; i < 20; i++) {
        const candidate = i === 0 ? slug : `${slug.slice(0, 35)}-${i + 1}`;
        const [r] = await q(
          `INSERT INTO workspaces (clerk_org_id, slug, name) VALUES ($1, $2, $3)
           ON CONFLICT (slug) DO NOTHING RETURNING id, clerk_org_id, slug, name`,
          [clerkOrgId, candidate, name],
        );
        if (r) return toWs(r);
      }
      throw new Error("no available slug for workspace");
    },

    async updateWorkspace(id, f) {
      try {
        const [r] = await q(
          `UPDATE workspaces SET slug = COALESCE($2, slug), name = COALESCE($3, name), updated_at = now()
            WHERE id = $1 RETURNING id, clerk_org_id, slug, name`,
          [id, f.slug?.toLowerCase() ?? null, f.name ?? null],
        );
        if (!r) throw new Error("workspace not found");
        return { ok: true, workspace: toWs(r) };
      } catch (err) {
        // 23505: unique_violation on workspaces.slug
        if ((err as { code?: string }).code === "23505") return { ok: false, error: "slug_taken" };
        throw err;
      }
    },

    async getInstallation(id) {
      const [r] = await q(`SELECT ${instCols} FROM github_installations WHERE installation_id = $1`, [id]);
      return r ? toInst(r) : null;
    },

    async listInstallations(workspaceId) {
      return (await q(`SELECT ${instCols} FROM github_installations WHERE workspace_id = $1 ORDER BY account_login`, [workspaceId])).map(toInst);
    },

    async linkInstallation(ws, inst) {
      const [existing] = await q(`SELECT workspace_id, status FROM github_installations WHERE installation_id = $1 FOR UPDATE`, [inst.installationId]);
      if (existing && String(existing.workspace_id) !== ws.id) return "already_linked";
      // Another live installation on the same account (partial unique index).
      const [other] = await q(
        `SELECT workspace_id FROM github_installations WHERE account_id = $1 AND status <> 'deleted' AND installation_id <> $2`,
        [inst.accountId, inst.installationId],
      );
      if (other) return "already_linked";
      await q(
        `INSERT INTO github_installations (installation_id, workspace_id, clerk_org_id, account_id, account_login, account_type,
           repository_selection, html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login, status)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'active')
         ON CONFLICT (installation_id) DO UPDATE SET account_login = EXCLUDED.account_login,
           repository_selection = EXCLUDED.repository_selection, html_url = EXCLUDED.html_url,
           status = 'active', updated_at = now()`,
        [
          inst.installationId, ws.id, ws.clerkOrgId, inst.accountId, inst.accountLogin, inst.accountType,
          inst.repositorySelection, inst.htmlUrl, inst.installedByUserId, inst.installedByGithubId, inst.installedByGithubLogin,
        ],
      );
      return "ok";
    },

    async updateInstallation(id, f) {
      await q(
        `UPDATE github_installations SET
           account_login = COALESCE($2, account_login),
           repository_selection = COALESCE($3, repository_selection),
           html_url = COALESCE($4, html_url),
           status = COALESCE($5, status),
           updated_at = now()
         WHERE installation_id = $1`,
        [id, f.accountLogin ?? null, f.repositorySelection ?? null, f.htmlUrl ?? null, f.status ?? null],
      );
    },

    async setSyncResult(id, error) {
      await q(`UPDATE github_installations SET last_synced_at = now(), last_sync_error = $2, updated_at = now() WHERE installation_id = $1`, [id, error]);
    },

    async markInstallationDeleted(id) {
      await q(`DELETE FROM workspace_repos WHERE github_app_installation_id = $1`, [id]);
      await q(`UPDATE github_installations SET status = 'deleted', updated_at = now() WHERE installation_id = $1`, [id]);
    },

    async detachInstallation(id) {
      await q(`DELETE FROM workspace_repos WHERE github_app_installation_id = $1`, [id]);
      await q(`DELETE FROM github_installations WHERE installation_id = $1`, [id]);
    },

    async listRepos(installationId) {
      return (await q(`SELECT ${repoCols} FROM workspace_repos WHERE github_app_installation_id = $1`, [installationId])).map(toRepo);
    },

    async listWorkspaceRepos(workspaceId) {
      return (
        await q(`SELECT ${repoCols} FROM workspace_repos WHERE workspace_id = $1 AND github_app_installation_id IS NOT NULL ORDER BY github_repo`, [workspaceId])
      ).map(toRepo);
    },

    async getRepo(id) {
      const [r] = await q(`SELECT ${repoCols} FROM workspace_repos WHERE id = $1 AND github_app_installation_id IS NOT NULL`, [id]);
      return r ? toRepo(r) : null;
    },

    async upsertRepo(inst, repo, enabledIfNew) {
      // Does the name belong to another repository (another installation, or pre-GitHub-App row)?
      const [clash] = await q(
        `SELECT id FROM workspace_repos WHERE github_repo = $1 AND github_repo_id IS DISTINCT FROM $2`,
        [repo.githubRepo, repo.githubRepoId],
      );
      if (clash) return "conflict";
      const [byId] = await q(`SELECT id, github_app_installation_id FROM workspace_repos WHERE github_repo_id = $1`, [repo.githubRepoId]);
      if (byId && Number(byId.github_app_installation_id) !== inst.installationId) return "conflict";
      if (byId) {
        await q(
          `UPDATE workspace_repos SET github_repo = $2, default_branch = $3, private = $4, updated_at = now() WHERE id = $1`,
          [byId.id, repo.githubRepo, repo.defaultBranch, repo.private],
        );
      } else {
        await q(
          `INSERT INTO workspace_repos (workspace_id, github_repo, github_app_installation_id, github_repo_id, default_branch, private, enabled)
           VALUES ($1, $2, $3, $4, $5, $6, $7)`,
          [inst.workspaceId, repo.githubRepo, inst.installationId, repo.githubRepoId, repo.defaultBranch, repo.private, enabledIfNew],
        );
      }
      return "ok";
    },

    async deleteRepos(ids) {
      if (ids.length) await q(`DELETE FROM workspace_repos WHERE id = ANY($1::uuid[])`, [ids]);
    },

    async setRepoEnabled(id, enabled) {
      await q(`UPDATE workspace_repos SET enabled = $2, updated_at = now() WHERE id = $1`, [id, enabled]);
    },

    async registerServiceAccount({ machineId, workspaceId, repoId }) {
      await q(
        `INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id)
         VALUES ($1, $2, $3)`,
        [machineId, workspaceId, repoId],
      );
    },

    async ownsServiceAccount({ machineId, workspaceId, repoId }) {
      const [r] = await q(
        `SELECT 1 FROM workspace_service_accounts
          WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3`,
        [machineId, workspaceId, repoId],
      );
      return Boolean(r);
    },

    async unregisterServiceAccount({ machineId, workspaceId, repoId }) {
      await q(
        `DELETE FROM workspace_service_accounts
          WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3`,
        [machineId, workspaceId, repoId],
      );
    },

    async recordDelivery(id, event, action, installationId) {
      await q(`DELETE FROM github_webhook_deliveries WHERE received_at < now() - interval '7 days'`);
      const rows = await q(
        `INSERT INTO github_webhook_deliveries (delivery_id, event, action, installation_id) VALUES ($1, $2, $3, $4)
         ON CONFLICT (delivery_id) DO NOTHING RETURNING delivery_id`,
        [id, event, action, installationId],
      );
      return rows.length === 1;
    },
  };
  return store;
}

export const store: Store = makeStore({ query: (t, p) => query(t, p) } as Queryable, false);

/** Single query for the internal route (§4.5, step 4). */
export async function findRepoForOrgs(repo: string, orgIds: string[], workspace: string | null = null): Promise<RepoRow | null> {
  const [r] = (
    await query(
      `SELECT w.id AS workspace_id, w.slug, r.github_repo, r.github_repo_id, r.github_app_installation_id, r.default_branch
         FROM workspace_repos r
         JOIN github_installations i ON i.installation_id = r.github_app_installation_id AND i.workspace_id = r.workspace_id
         JOIN workspaces w ON w.id = r.workspace_id
        WHERE r.github_repo = $1
          AND r.enabled
          AND r.github_repo_id IS NOT NULL
          AND i.status = 'active'
          AND w.clerk_org_id = ANY($2::text[])
          AND ($3::text IS NULL OR w.slug = $3)
        LIMIT 1`,
      [repo, orgIds, workspace],
    )
  ).rows as Row[];
  if (!r) return null;
  return {
    workspaceId: String(r.workspace_id),
    workspaceSlug: String(r.slug),
    githubRepo: String(r.github_repo),
    githubRepoId: Number(r.github_repo_id),
    installationId: Number(r.github_app_installation_id),
    defaultBranch: String(r.default_branch),
  };
}

export async function findRepoForMachine(machineId: string, repo: string, workspace: string | null = null): Promise<RepoRow | null> {
  const [r] = (
    await query(
      `SELECT w.id AS workspace_id, w.slug, r.github_repo, r.github_repo_id, r.github_app_installation_id, r.default_branch
         FROM workspace_service_accounts s
         JOIN workspace_repos r ON r.id = s.repo_id AND r.workspace_id = s.workspace_id
         JOIN github_installations i ON i.installation_id = r.github_app_installation_id AND i.workspace_id = r.workspace_id
         JOIN workspaces w ON w.id = r.workspace_id
        WHERE s.machine_id = $1
          AND r.github_repo = $2
          AND r.enabled
          AND r.github_repo_id IS NOT NULL
          AND i.status = 'active'
          AND ($3::text IS NULL OR w.slug = $3)
        LIMIT 1`,
      [machineId, repo, workspace],
    )
  ).rows as Row[];
  if (!r) return null;
  return {
    workspaceId: String(r.workspace_id),
    workspaceSlug: String(r.slug),
    githubRepo: String(r.github_repo),
    githubRepoId: Number(r.github_repo_id),
    installationId: Number(r.github_app_installation_id),
    defaultBranch: String(r.default_branch),
  };
}
