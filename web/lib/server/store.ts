import "server-only";
import type { InstallationDetachImpact, InstallationRow, RepoRecord, Store, WorkspaceRow } from "@/lib/store";
import type { RepoRow } from "@/lib/repo-token";
import type { ClientSecretInfo } from "@/lib/client-credentials";
import { query, withTransaction, type Queryable } from "./db";

type Row = Record<string, unknown>;

const instCols = `installation_id, workspace_id, org_id, account_id, account_login, account_type,
  repository_selection, html_url, status, last_synced_at, last_sync_error`;
const repoCols = `id, workspace_id, github_app_installation_id, github_repo, github_repo_id, default_branch, private, enabled`;

const toInst = (r: Row): InstallationRow => ({
  installationId: Number(r.installation_id),
  workspaceId: String(r.workspace_id),
  orgId: String(r.org_id),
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

const toSecret = (r: Row): ClientSecretInfo => ({
  id: String(r.id),
  name: String(r.name),
  createdBy: String(r.created_by),
  createdAt: new Date(r.created_at as string).toISOString(),
  lastUsedAt: r.last_used_at ? new Date(r.last_used_at as string).toISOString() : null,
});

const toWs = (r: Row): WorkspaceRow => ({ id: String(r.id), orgId: String(r.org_id), slug: String(r.slug), name: String(r.name) });

function makeStore(db: Queryable, inTx: boolean): Store {
  const q = async (text: string, params: unknown[] = []) => (await db.query(text, params)).rows as Row[];
  const store: Store = {
    async withTransaction(fn) {
      if (inTx) return fn(store);
      return withTransaction((client) => fn(makeStore(client, true)));
    },

    async getWorkspaceByOrg(orgId) {
      const [r] = await q(`SELECT id, org_id, slug, name FROM workspaces WHERE org_id = $1`, [orgId]);
      return r ? toWs(r) : null;
    },

    async getWorkspaceBySlug(slug) {
      const [r] = await q(`SELECT id, org_id, slug, name FROM workspaces WHERE slug = $1`, [slug.toLowerCase()]);
      return r ? toWs(r) : null;
    },

    async upsertWorkspace(orgId, slug, name) {
      const existing = await store.getWorkspaceByOrg(orgId);
      if (existing) {
        const [r] = await q(`UPDATE workspaces SET name = $2, updated_at = now() WHERE id = $1 RETURNING id, org_id, slug, name`, [existing.id, name]);
        return toWs(r);
      }
      // Free slug: append a suffix on collision.
      for (let i = 0; i < 20; i++) {
        const candidate = i === 0 ? slug : `${slug.slice(0, 35)}-${i + 1}`;
        const [r] = await q(
          `INSERT INTO workspaces (org_id, slug, name) VALUES ($1, $2, $3)
           ON CONFLICT (slug) DO NOTHING RETURNING id, org_id, slug, name`,
          [orgId, candidate, name],
        );
        if (r) return toWs(r);
      }
      throw new Error("no available slug for workspace");
    },

    async updateWorkspace(id, f) {
      try {
        const [r] = await q(
          `UPDATE workspaces SET slug = COALESCE($2, slug), name = COALESCE($3, name), updated_at = now()
            WHERE id = $1 RETURNING id, org_id, slug, name`,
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

    async getInstallationDetachImpact(id) {
      const rows = await q(
        `SELECT i.installation_id, i.account_login,
                r.id AS repo_id, r.github_repo, r.enabled,
                s.machine_id, s.client_id,
                c.id AS secret_id, c.name AS secret_name, c.created_at AS secret_created_at,
                c.last_used_at AS secret_last_used_at
           FROM github_installations i
           LEFT JOIN workspace_repos r
             ON r.github_app_installation_id = i.installation_id AND r.workspace_id = i.workspace_id
           LEFT JOIN workspace_service_accounts s
             ON s.repo_id = r.id AND s.workspace_id = r.workspace_id
           LEFT JOIN workspace_service_account_secrets c ON c.machine_id = s.machine_id
          WHERE i.installation_id = $1 AND i.status <> 'deleted'
          ORDER BY r.github_repo, s.machine_id, c.created_at, c.id`,
        [id],
      );
      if (!rows.length) return null;

      const first = rows[0];
      const repos = new Map<string, { id: string; githubRepo: string; enabled: boolean }>();
      const serviceAccounts = new Map<string, InstallationDetachImpact["serviceAccounts"][number]>();
      for (const row of rows) {
        if (row.repo_id != null) {
          const repoId = String(row.repo_id);
          if (!repos.has(repoId)) repos.set(repoId, { id: repoId, githubRepo: String(row.github_repo), enabled: Boolean(row.enabled) });
        }
        if (row.machine_id == null || row.repo_id == null) continue;
        const machineId = String(row.machine_id);
        let account = serviceAccounts.get(machineId);
        if (!account) {
          account = {
            machineId,
            clientId: String(row.client_id),
            repoId: String(row.repo_id),
            githubRepo: String(row.github_repo),
            secrets: [],
          };
          serviceAccounts.set(machineId, account);
        }
        if (row.secret_id != null) {
          account.secrets.push({
            id: String(row.secret_id),
            name: String(row.secret_name),
            createdAt: new Date(row.secret_created_at as string).toISOString(),
            lastUsedAt: row.secret_last_used_at ? new Date(row.secret_last_used_at as string).toISOString() : null,
          });
        }
      }
      return {
        installationId: Number(first.installation_id),
        accountLogin: String(first.account_login),
        repos: [...repos.values()],
        serviceAccounts: [...serviceAccounts.values()],
      };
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
        `INSERT INTO github_installations (installation_id, workspace_id, org_id, account_id, account_login, account_type,
           repository_selection, html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login, status)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'active')
         ON CONFLICT (installation_id) DO UPDATE SET account_login = EXCLUDED.account_login,
           repository_selection = EXCLUDED.repository_selection, html_url = EXCLUDED.html_url,
           status = 'active', updated_at = now()`,
        [
          inst.installationId, ws.id, ws.orgId, inst.accountId, inst.accountLogin, inst.accountType,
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

    async serviceAccountClientId({ machineId, workspaceId, repoId }) {
      const [r] = await q(
        `SELECT client_id FROM workspace_service_accounts
          WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3`,
        [machineId, workspaceId, repoId],
      );
      return r ? String(r.client_id) : null;
    },

    async listClientSecrets({ machineId, workspaceId, repoId }) {
      const rows = await q(
        `SELECT c.id, c.name, c.created_by, c.created_at, c.last_used_at
           FROM workspace_service_account_secrets c
           JOIN workspace_service_accounts s ON s.machine_id = c.machine_id
          WHERE s.machine_id = $1 AND s.workspace_id = $2 AND s.repo_id = $3
          ORDER BY c.created_at`,
        [machineId, workspaceId, repoId],
      );
      return rows.map(toSecret);
    },

    async addClientSecret(input) {
      if (!inTx) return withTransaction((client) => makeStore(client, true).addClientSecret(input));
      const { machineId, workspaceId, repoId, name, secretHash, createdBy, max } = input;
      // Locks the account row: two concurrent creations can't both pass the limit.
      const [acct] = await q(
        `SELECT machine_id FROM workspace_service_accounts
          WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3 FOR UPDATE`,
        [machineId, workspaceId, repoId],
      );
      if (!acct) return null;
      const [n] = await q(`SELECT count(*)::int AS n FROM workspace_service_account_secrets WHERE machine_id = $1`, [machineId]);
      if (Number(n.n) >= max) return "limit" as const;
      const [r] = await q(
        `INSERT INTO workspace_service_account_secrets (machine_id, name, secret_hash, created_by)
         VALUES ($1, $2, $3, $4) RETURNING id, created_at`,
        [machineId, name, secretHash, createdBy],
      );
      return { id: String(r.id), createdAt: new Date(r.created_at as string).toISOString() };
    },

    async revokeClientSecret({ machineId, workspaceId, repoId, secretId }) {
      if (!/^[0-9a-f-]{36}$/i.test(secretId)) return false;
      const rows = await q(
        `DELETE FROM workspace_service_account_secrets c
          USING workspace_service_accounts s
          WHERE c.id = $4 AND c.machine_id = s.machine_id
            AND s.machine_id = $1 AND s.workspace_id = $2 AND s.repo_id = $3
          RETURNING c.id`,
        [machineId, workspaceId, repoId, secretId],
      );
      return rows.length === 1;
    },

    async findClientCredential(clientId) {
      const rows = await q(
        `SELECT s.machine_id, ${repoCols.split(", ").map((c) => `r.${c}`).join(", ")}, c.id AS secret_id, c.secret_hash
           FROM workspace_service_accounts s
           JOIN workspace_repos r ON r.id = s.repo_id AND r.workspace_id = s.workspace_id
           JOIN github_installations i ON i.installation_id = r.github_app_installation_id AND i.workspace_id = r.workspace_id
           LEFT JOIN workspace_service_account_secrets c ON c.machine_id = s.machine_id
          WHERE s.client_id = $1 AND r.enabled AND r.github_repo_id IS NOT NULL AND i.status = 'active'`,
        [clientId],
      );
      if (!rows.length) return null;
      return {
        machineId: String(rows[0].machine_id),
        repo: toRepo(rows[0]),
        secrets: rows.filter((r) => r.secret_id).map((r) => ({ id: String(r.secret_id), secretHash: String(r.secret_hash) })),
      };
    },

    async touchClientSecret(secretId) {
      await q(`UPDATE workspace_service_account_secrets SET last_used_at = now() WHERE id = $1`, [secretId]);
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
          AND w.org_id = ANY($2::text[])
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
