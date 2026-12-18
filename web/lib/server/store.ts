import "server-only";
import type {
  InstallationDetachImpact,
  InstallationRow,
  RepoRecord,
  Store,
  WorkspaceRow,
  StorageProvider,
  ProvisioningState,
  ByoMigrationCandidate,
} from "@/lib/store";
import type { RepoRow } from "@/lib/repo-token";
import type { ClientSecretInfo } from "@/lib/client-credentials";
import { query, withTransaction, type Queryable } from "./db";

type Row = Record<string, unknown>;

const instCols = `installation_id, workspace_id, org_id, account_id, account_login, account_type,
  repository_selection, html_url, status, backup_only, last_synced_at, last_sync_error`;
const repoCols = `id, workspace_id, storage_provider, repo_slug, github_app_installation_id, github_repo, github_repo_id, storage_org, storage_installation_id, storage_repo_name, storage_repo_id, migrated_from_github_repo_id, provisioning_state, provisioning_error, default_branch, private, enabled`;

const toInst = (r: Row): InstallationRow => ({
  installationId: Number(r.installation_id),
  workspaceId: String(r.workspace_id),
  orgId: String(r.org_id),
  accountId: Number(r.account_id),
  accountLogin: String(r.account_login),
  accountType: r.account_type as InstallationRow["accountType"],
  repositorySelection:
    r.repository_selection as InstallationRow["repositorySelection"],
  htmlUrl: String(r.html_url),
  status: r.status as InstallationRow["status"],
  backupOnly: Boolean(r.backup_only),
  lastSyncedAt: r.last_synced_at
    ? new Date(r.last_synced_at as string).toISOString()
    : null,
  lastSyncError: (r.last_sync_error as string | null) ?? null,
});

const toRepo = (r: Row): RepoRecord => ({
  id: String(r.id),
  workspaceId: String(r.workspace_id),
  storageProvider:
    (r.storage_provider as StorageProvider | undefined) ?? "byo_github",
  repoSlug: (r.repo_slug as string | null) ?? null,
  installationId:
    r.github_app_installation_id == null
      ? null
      : Number(r.github_app_installation_id),
  githubRepo: String(r.github_repo),
  githubRepoId: r.github_repo_id == null ? null : Number(r.github_repo_id),
  storageOrg: (r.storage_org as string | null) ?? null,
  storageInstallationId:
    r.storage_installation_id == null
      ? null
      : Number(r.storage_installation_id),
  storageRepoName: (r.storage_repo_name as string | null) ?? null,
  storageRepoId: r.storage_repo_id == null ? null : Number(r.storage_repo_id),
  migratedFromGithubRepoId:
    r.migrated_from_github_repo_id == null
      ? null
      : Number(r.migrated_from_github_repo_id),
  provisioningState:
    (r.provisioning_state as ProvisioningState | undefined) ?? "ready",
  provisioningError: (r.provisioning_error as string | null) ?? null,
  defaultBranch: String(r.default_branch),
  private: Boolean(r.private),
  enabled: Boolean(r.enabled),
});

const toSecret = (r: Row): ClientSecretInfo => ({
  id: String(r.id),
  name: String(r.name),
  createdBy: String(r.created_by),
  createdAt: new Date(r.created_at as string).toISOString(),
  lastUsedAt: r.last_used_at
    ? new Date(r.last_used_at as string).toISOString()
    : null,
});

const toWs = (r: Row): WorkspaceRow => ({
  id: String(r.id),
  orgId: String(r.org_id),
  slug: String(r.slug),
  name: String(r.name),
});

function makeStore(db: Queryable, inTx: boolean): Store {
  const q = async (text: string, params: unknown[] = []) =>
    (await db.query(text, params)).rows as Row[];
  const store: Store = {
    async withTransaction(fn) {
      if (inTx) return fn(store);
      return withTransaction((client) => fn(makeStore(client, true)));
    },

    async getWorkspaceByOrg(orgId) {
      const [r] = await q(
        `SELECT id, org_id, slug, name FROM workspaces WHERE org_id = $1`,
        [orgId],
      );
      return r ? toWs(r) : null;
    },

    async getWorkspaceBySlug(slug) {
      const [r] = await q(
        `SELECT id, org_id, slug, name FROM workspaces WHERE slug = $1`,
        [slug.toLowerCase()],
      );
      return r ? toWs(r) : null;
    },

    async upsertWorkspace(orgId, slug, name) {
      const existing = await store.getWorkspaceByOrg(orgId);
      if (existing) {
        const [r] = await q(
          `UPDATE workspaces SET name = $2, updated_at = now() WHERE id = $1 RETURNING id, org_id, slug, name`,
          [existing.id, name],
        );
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
        if ((err as { code?: string }).code === "23505")
          return { ok: false, error: "slug_taken" };
        throw err;
      }
    },

    async getInstallation(id) {
      const [r] = await q(
        `SELECT ${instCols} FROM github_installations WHERE installation_id = $1`,
        [id],
      );
      return r ? toInst(r) : null;
    },

    async getInstallationDetachImpact(id) {
      const rows = await q(
        `SELECT i.installation_id, i.account_login,
                (SELECT count(*) FROM github_backups b WHERE b.installation_id = i.installation_id) AS backup_count,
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
      const repos = new Map<
        string,
        { id: string; githubRepo: string; enabled: boolean }
      >();
      const serviceAccounts = new Map<
        string,
        InstallationDetachImpact["serviceAccounts"][number]
      >();
      for (const row of rows) {
        if (row.repo_id != null) {
          const repoId = String(row.repo_id);
          if (!repos.has(repoId))
            repos.set(repoId, {
              id: repoId,
              githubRepo: String(row.github_repo),
              enabled: Boolean(row.enabled),
            });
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
            lastUsedAt: row.secret_last_used_at
              ? new Date(row.secret_last_used_at as string).toISOString()
              : null,
          });
        }
      }
      return {
        installationId: Number(first.installation_id),
        accountLogin: String(first.account_login),
        backupCount: Number(first.backup_count),
        repos: [...repos.values()],
        serviceAccounts: [...serviceAccounts.values()],
      };
    },

    async listInstallations(workspaceId) {
      return (
        await q(
          `SELECT ${instCols} FROM github_installations WHERE workspace_id = $1 ORDER BY account_login`,
          [workspaceId],
        )
      ).map(toInst);
    },

    async linkInstallation(ws, inst) {
      const [existing] = await q(
        `SELECT workspace_id, status FROM github_installations WHERE installation_id = $1 FOR UPDATE`,
        [inst.installationId],
      );
      if (existing && String(existing.workspace_id) !== ws.id)
        return "already_linked";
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
          inst.installationId,
          ws.id,
          ws.orgId,
          inst.accountId,
          inst.accountLogin,
          inst.accountType,
          inst.repositorySelection,
          inst.htmlUrl,
          inst.installedByUserId,
          inst.installedByGithubId,
          inst.installedByGithubLogin,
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
        [
          id,
          f.accountLogin ?? null,
          f.repositorySelection ?? null,
          f.htmlUrl ?? null,
          f.status ?? null,
        ],
      );
    },

    async setSyncResult(id, error) {
      await q(
        `UPDATE github_installations SET last_synced_at = now(), last_sync_error = $2, updated_at = now() WHERE installation_id = $1`,
        [id, error],
      );
    },

    async markInstallationDeleted(id) {
      await q(
        `DELETE FROM workspace_repos WHERE github_app_installation_id = $1`,
        [id],
      );
      await q(
        `UPDATE github_installations SET status = 'deleted', updated_at = now() WHERE installation_id = $1`,
        [id],
      );
    },

    async detachInstallation(id) {
      await q(
        `DELETE FROM workspace_repos WHERE github_app_installation_id = $1`,
        [id],
      );
      await q(`DELETE FROM github_installations WHERE installation_id = $1`, [
        id,
      ]);
    },

    async listRepos(installationId) {
      return (
        await q(
          `SELECT ${repoCols} FROM workspace_repos WHERE github_app_installation_id = $1`,
          [installationId],
        )
      ).map(toRepo);
    },

    async listWorkspaceRepos(workspaceId) {
      return (
        await q(
          `SELECT ${repoCols} FROM workspace_repos WHERE workspace_id = $1 AND (storage_provider = 'managed_github' OR github_app_installation_id IS NOT NULL) ORDER BY github_repo`,
          [workspaceId],
        )
      ).map(toRepo);
    },

    async getRepo(id) {
      const [r] = await q(
        `SELECT ${repoCols} FROM workspace_repos WHERE id = $1 AND (storage_provider = 'managed_github' OR github_app_installation_id IS NOT NULL)`,
        [id],
      );
      return r ? toRepo(r) : null;
    },

    async getManagedRepo(workspaceId, repoSlug) {
      const [r] = await q(
        `SELECT ${repoCols} FROM workspace_repos WHERE workspace_id = $1 AND repo_slug = $2 AND storage_provider = 'managed_github'`,
        [workspaceId, repoSlug.toLowerCase()],
      );
      return r ? toRepo(r) : null;
    },
    async listByoRepos(filter = {}) {
      const conditions = ["r.storage_provider = 'byo_github'"];
      const params: unknown[] = [];
      if (filter.workspaceSlug != null) {
        params.push(filter.workspaceSlug.toLowerCase());
        conditions.push(`lower(w.slug) = $${params.length}`);
      }
      if (filter.githubRepo != null) {
        params.push(filter.githubRepo.toLowerCase());
        conditions.push(`lower(r.github_repo) = $${params.length}`);
      }
      const qualifiedRepoCols = repoCols
        .split(",")
        .map((c) => `r.${c.trim()}`)
        .join(", ");
      const rows = await q(
        `SELECT ${qualifiedRepoCols}, w.id AS workspace_id_for_candidate, w.org_id, w.slug, w.name,
                i.status AS installation_status,
                (SELECT count(*)::int FROM workspace_service_accounts sa WHERE sa.repo_id = r.id) AS service_account_count,
                COALESCE((SELECT array_agg(m.repo_slug ORDER BY m.repo_slug)
                            FROM workspace_repos m
                           WHERE m.workspace_id = r.workspace_id
                             AND m.storage_provider = 'managed_github'
                             AND m.repo_slug IS NOT NULL), ARRAY[]::text[]) AS existing_managed_slugs
           FROM workspace_repos r
           JOIN workspaces w ON w.id = r.workspace_id
           LEFT JOIN github_installations i
             ON i.installation_id = r.github_app_installation_id
            AND i.workspace_id = r.workspace_id
          WHERE ${conditions.join(" AND ")}
          ORDER BY w.slug, r.github_repo`,
        params,
      );
      return rows.map((row) => ({
        repo: toRepo(row),
        workspace: {
          id: String(row.workspace_id_for_candidate),
          orgId: String(row.org_id),
          slug: String(row.slug),
          name: String(row.name),
        },
        installationStatus: row.installation_status == null ? null : String(row.installation_status),
        serviceAccountCount: Number(row.service_account_count ?? 0),
        existingManagedSlugs: Array.isArray(row.existing_managed_slugs)
          ? (row.existing_managed_slugs as unknown[]).map(String)
          : [],
      } satisfies ByoMigrationCandidate));
    },
    async promoteByoRepoToManaged(input) {
      const [r] = await q(
        `UPDATE workspace_repos
            SET storage_provider = 'managed_github',
                github_app_installation_id = NULL,
                private = true,
                repo_slug = $2,
                storage_org = $3,
                storage_installation_id = $4,
                storage_repo_name = $5,
                storage_repo_id = $6,
                migrated_from_github_repo_id = COALESCE(
                  migrated_from_github_repo_id,
                  CASE WHEN github_repo_id > 0 THEN github_repo_id ELSE NULL END
                ),
                github_repo = $3 || '/' || $5,
                github_repo_id = $6,
                default_branch = $7,
                provisioning_state = 'ready',
                provisioning_error = NULL,
                updated_at = now()
          WHERE id = $1 AND storage_provider = 'byo_github'
        RETURNING ${repoCols}`,
        [input.repoId, input.repoSlug.toLowerCase(), input.storageOrg.toLowerCase(), input.storageInstallationId, input.storageRepoName, input.storageRepoId, input.defaultBranch],
      );
      return r ? toRepo(r) : null;
    },
    async createManagedRepoPlaceholder(input) {
      const [r] = await q(
        `INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, provisioning_error, default_branch, private, enabled, github_app_installation_id, github_repo_id, storage_repo_id)
        VALUES ($1, $2, $3, 'managed_github', $4, $5, $6, 'provisioning', NULL, $7, true, false, NULL, NULL, NULL)
        ON CONFLICT (workspace_id, repo_slug) WHERE storage_provider = 'managed_github' DO NOTHING RETURNING ${repoCols}`,
        [
          input.workspaceId,
          `${input.storageOrg}/${input.storageRepoName}`,
          input.repoSlug.toLowerCase(),
          input.storageOrg.toLowerCase(),
          input.storageInstallationId,
          input.storageRepoName,
          input.defaultBranch ?? "main",
        ],
      );
      if (r) return toRepo(r);
      const existing = await store.getManagedRepo(
        input.workspaceId,
        input.repoSlug,
      );
      if (!existing)
        throw new Error("managed repository placeholder unavailable");
      return existing;
    },
    async markManagedRepoProvisioning(id) {
      const [r] = await q(
        `UPDATE workspace_repos SET provisioning_state = 'provisioning', provisioning_error = NULL, enabled = false, updated_at = now() WHERE id = $1 AND storage_provider = 'managed_github' RETURNING ${repoCols}`,
        [id],
      );
      return r ? toRepo(r) : null;
    },
    async markManagedRepoReady(id, input) {
      const [r] = await q(
        `UPDATE workspace_repos SET storage_repo_id = $2, github_repo_id = $2, default_branch = $3, provisioning_state = 'ready', provisioning_error = NULL, enabled = true, updated_at = now() WHERE id = $1 AND storage_provider = 'managed_github' RETURNING ${repoCols}`,
        [id, input.storageRepoId, input.defaultBranch],
      );
      return r ? toRepo(r) : null;
    },
    async markManagedRepoFailed(id, error) {
      const [r] = await q(
        `UPDATE workspace_repos SET provisioning_state = 'failed', provisioning_error = $2, enabled = false, updated_at = now() WHERE id = $1 AND storage_provider = 'managed_github' RETURNING ${repoCols}`,
        [id, error.slice(0, 500)],
      );
      return r ? toRepo(r) : null;
    },
    async countManagedReposByShard() {
      const rows = await q(
        `SELECT storage_installation_id, count(*)::int AS count FROM workspace_repos WHERE storage_provider = 'managed_github' GROUP BY storage_installation_id`,
      );
      return new Map(
        rows
          .filter((r) => r.storage_installation_id != null)
          .map((r) => [Number(r.storage_installation_id), Number(r.count)]),
      );
    },
    async upsertRepo(inst, repo, enabledIfNew) {
      // A sync may have enumerated repositories before the operator converted
      // this installation. Hold the lock through the enclosing sync transaction.
      const [current] = await q(
        `SELECT backup_only FROM github_installations
          WHERE installation_id = $1 AND workspace_id = $2 AND status = 'active' FOR SHARE`,
        [inst.installationId, inst.workspaceId],
      );
      if (!current || current.backup_only) return "conflict";
      const [migrated] = await q(
        `SELECT workspace_id FROM workspace_repos WHERE migrated_from_github_repo_id = $1`,
        [repo.githubRepoId],
      );
      if (migrated)
        return String(migrated.workspace_id) === inst.workspaceId
          ? "ok"
          : "conflict";
      // Does the name belong to another repository (another installation, or pre-GitHub-App row)?
      const [clash] = await q(
        `SELECT id FROM workspace_repos WHERE github_repo = $1 AND github_repo_id IS DISTINCT FROM $2`,
        [repo.githubRepo, repo.githubRepoId],
      );
      if (clash) return "conflict";
      const [byId] = await q(
        `SELECT id, github_app_installation_id FROM workspace_repos WHERE github_repo_id = $1`,
        [repo.githubRepoId],
      );
      if (
        byId &&
        Number(byId.github_app_installation_id) !== inst.installationId
      )
        return "conflict";
      if (byId) {
        await q(
          `UPDATE workspace_repos SET github_repo = $2, default_branch = $3, private = $4, updated_at = now() WHERE id = $1 AND storage_provider = 'byo_github'`,
          [byId.id, repo.githubRepo, repo.defaultBranch, repo.private],
        );
      } else {
        const [inserted] = await q(
          `INSERT INTO workspace_repos (workspace_id, github_repo, github_app_installation_id, github_repo_id, default_branch, private, enabled, storage_provider, provisioning_state)
           SELECT $1::uuid, $2::text, $3::bigint, $4::bigint, $5::text, $6::boolean, $7::boolean, 'byo_github', 'ready'
           WHERE NOT EXISTS (
             SELECT 1 FROM workspace_repos WHERE migrated_from_github_repo_id = $4::bigint
           )
           RETURNING id`,
          [
            inst.workspaceId,
            repo.githubRepo,
            inst.installationId,
            repo.githubRepoId,
            repo.defaultBranch,
            repo.private,
            enabledIfNew,
          ],
        );
        if (!inserted) {
          const [migratedAfter] = await q(
            `SELECT workspace_id FROM workspace_repos WHERE migrated_from_github_repo_id = $1`,
            [repo.githubRepoId],
          );
          if (
            migratedAfter &&
            String(migratedAfter.workspace_id) !== inst.workspaceId
          )
            return "conflict";
        }
      }
      return "ok";
    },

    async deleteRepos(ids) {
      if (ids.length)
        await q(`DELETE FROM workspace_repos WHERE id = ANY($1::uuid[])`, [
          ids,
        ]);
    },

    async setRepoEnabled(id, enabled) {
      await q(
        `UPDATE workspace_repos SET enabled = $2, updated_at = now() WHERE id = $1`,
        [id, enabled],
      );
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
      if (!inTx)
        return withTransaction((client) =>
          makeStore(client, true).addClientSecret(input),
        );
      const {
        machineId,
        workspaceId,
        repoId,
        name,
        secretHash,
        createdBy,
        max,
      } = input;
      // Locks the account row: two concurrent creations can't both pass the limit.
      const [acct] = await q(
        `SELECT machine_id FROM workspace_service_accounts
          WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3 FOR UPDATE`,
        [machineId, workspaceId, repoId],
      );
      if (!acct) return null;
      const [n] = await q(
        `SELECT count(*)::int AS n FROM workspace_service_account_secrets WHERE machine_id = $1`,
        [machineId],
      );
      if (Number(n.n) >= max) return "limit" as const;
      const [r] = await q(
        `INSERT INTO workspace_service_account_secrets (machine_id, name, secret_hash, created_by)
         VALUES ($1, $2, $3, $4) RETURNING id, created_at`,
        [machineId, name, secretHash, createdBy],
      );
      return {
        id: String(r.id),
        createdAt: new Date(r.created_at as string).toISOString(),
      };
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
        `SELECT s.machine_id, ${repoCols
          .split(", ")
          .map((c) => `r.${c}`)
          .join(", ")}, c.id AS secret_id, c.secret_hash
           FROM workspace_service_accounts s
           JOIN workspace_repos r ON r.id = s.repo_id AND r.workspace_id = s.workspace_id
           LEFT JOIN github_installations i ON i.installation_id = r.github_app_installation_id AND i.workspace_id = r.workspace_id
           LEFT JOIN workspace_service_account_secrets c ON c.machine_id = s.machine_id
          WHERE s.client_id = $1 AND r.enabled AND ((r.storage_provider = 'managed_github' AND r.provisioning_state = 'ready' AND r.storage_repo_id IS NOT NULL) OR (r.storage_provider = 'byo_github' AND r.github_repo_id IS NOT NULL AND i.status = 'active'))`,
        [clientId],
      );
      if (!rows.length) return null;
      return {
        machineId: String(rows[0].machine_id),
        repo: toRepo(rows[0]),
        secrets: rows
          .filter((r) => r.secret_id)
          .map((r) => ({
            id: String(r.secret_id),
            secretHash: String(r.secret_hash),
          })),
      };
    },

    async touchClientSecret(secretId) {
      await q(
        `UPDATE workspace_service_account_secrets SET last_used_at = now() WHERE id = $1`,
        [secretId],
      );
    },

    async recordDelivery(id, event, action, installationId) {
      await q(
        `DELETE FROM github_webhook_deliveries WHERE received_at < now() - interval '7 days'`,
      );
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

export const store: Store = makeStore(
  { query: (t, p) => query(t, p) } as Queryable,
  false,
);

/** Single query for the internal route (§4.5, step 4). */
export async function findRepoForOrgs(
  repo: string,
  orgIds: string[],
  workspace: string | null = null,
): Promise<RepoRow | null> {
  const [r] = (
    await query(
      `SELECT w.id AS workspace_id, w.slug, r.github_repo, r.repo_slug, r.github_repo_id, r.github_app_installation_id, r.default_branch,
      r.storage_provider, r.storage_org, r.storage_repo_name, r.storage_installation_id, r.storage_repo_id
    FROM workspace_repos r LEFT JOIN github_installations i ON i.installation_id = r.github_app_installation_id AND i.workspace_id = r.workspace_id
    JOIN workspaces w ON w.id = r.workspace_id
    WHERE r.enabled AND w.org_id = ANY($2::text[]) AND ($3::text IS NULL OR w.slug = $3)
      AND ((r.storage_provider = 'managed_github' AND (w.slug || '/' || r.repo_slug) = $1 AND r.provisioning_state = 'ready' AND r.storage_repo_id IS NOT NULL AND i.installation_id IS NULL)
        OR (r.storage_provider = 'byo_github' AND r.github_repo = $1 AND r.github_repo_id IS NOT NULL AND i.status = 'active'))
    ORDER BY CASE WHEN $3::text IS NOT NULL THEN CASE WHEN r.storage_provider = 'byo_github' THEN 0 ELSE 1 END ELSE CASE WHEN r.storage_provider = 'managed_github' THEN 0 ELSE 1 END END, r.id
    LIMIT 1`,
      [repo, orgIds, workspace],
    )
  ).rows as Row[];
  if (!r) return null;
  const managed = r.storage_provider === "managed_github";
  return {
    workspaceId: String(r.workspace_id),
    workspaceSlug: String(r.slug),
    githubRepo: managed
      ? `${r.slug}/${String(r.repo_slug)}`
      : String(r.github_repo),
    githubRepoId: Number(managed ? r.storage_repo_id : r.github_repo_id),
    installationId: Number(
      managed ? r.storage_installation_id : r.github_app_installation_id,
    ),
    defaultBranch: String(r.default_branch),
    storageProvider: managed ? "managed_github" : "byo_github",
    upstreamRepo: managed
      ? `${r.storage_org}/${r.storage_repo_name}`
      : undefined,
  };
}

export async function findRepoForMachine(
  machineId: string,
  repo: string,
  workspace: string | null = null,
): Promise<RepoRow | null> {
  const [r] = (
    await query(
      `SELECT w.id AS workspace_id, w.slug, r.github_repo, r.repo_slug, r.github_repo_id, r.github_app_installation_id, r.default_branch,
      r.storage_provider, r.storage_org, r.storage_repo_name, r.storage_installation_id, r.storage_repo_id
    FROM workspace_service_accounts s JOIN workspace_repos r ON r.id = s.repo_id AND r.workspace_id = s.workspace_id
    LEFT JOIN github_installations i ON i.installation_id = r.github_app_installation_id AND i.workspace_id = r.workspace_id
    JOIN workspaces w ON w.id = r.workspace_id
    WHERE s.machine_id = $1 AND r.enabled AND ($3::text IS NULL OR w.slug = $3)
      AND ((r.storage_provider = 'managed_github' AND (w.slug || '/' || r.repo_slug) = $2 AND r.provisioning_state = 'ready' AND r.storage_repo_id IS NOT NULL AND i.installation_id IS NULL)
        OR (r.storage_provider = 'byo_github' AND r.github_repo = $2 AND r.github_repo_id IS NOT NULL AND i.status = 'active'))
    ORDER BY CASE WHEN $3::text IS NOT NULL THEN CASE WHEN r.storage_provider = 'byo_github' THEN 0 ELSE 1 END ELSE CASE WHEN r.storage_provider = 'managed_github' THEN 0 ELSE 1 END END, r.id
    LIMIT 1`,
      [machineId, repo, workspace],
    )
  ).rows as Row[];
  if (!r) return null;
  const managed = r.storage_provider === "managed_github";
  return {
    workspaceId: String(r.workspace_id),
    workspaceSlug: String(r.slug),
    githubRepo: managed
      ? `${r.slug}/${String(r.repo_slug)}`
      : String(r.github_repo),
    githubRepoId: Number(managed ? r.storage_repo_id : r.github_repo_id),
    installationId: Number(
      managed ? r.storage_installation_id : r.github_app_installation_id,
    ),
    defaultBranch: String(r.default_branch),
    storageProvider: managed ? "managed_github" : "byo_github",
    upstreamRepo: managed
      ? `${r.storage_org}/${r.storage_repo_name}`
      : undefined,
  };
}
