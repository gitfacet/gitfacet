// In-memory store for tests: same uniqueness rules as the SQL schema (0001, 0002).
import { randomBytes, randomUUID } from "node:crypto";
import type { ClientSecretInfo } from "../client-credentials.ts";
import type {
  InstallationDetachImpact,
  InstallationRow,
  RepoRecord,
  ServiceAccountKey,
  Store,
  WorkspaceRow,
} from "../store.ts";

export type MemoryState = {
  workspaces: WorkspaceRow[];
  installations: InstallationRow[];
  repos: RepoRecord[];
  serviceAccounts: (ServiceAccountKey & { clientId: string })[];
  clientSecrets: (ClientSecretInfo & {
    machineId: string;
    secretHash: string;
  })[];
  deliveries: Set<string>;
  writes: number;
  calls: Record<string, number>;
};

export function memoryState(): MemoryState {
  return {
    workspaces: [],
    installations: [],
    repos: [],
    serviceAccounts: [],
    clientSecrets: [],
    deliveries: new Set(),
    writes: 0,
    calls: {},
  };
}

export function memoryStore(
  s: MemoryState = memoryState(),
): Store & { state: MemoryState } {
  const account = (k: ServiceAccountKey) =>
    s.serviceAccounts.find(
      (x) =>
        x.machineId === k.machineId &&
        x.workspaceId === k.workspaceId &&
        x.repoId === k.repoId,
    );
  const count = (name: string) => (s.calls[name] = (s.calls[name] ?? 0) + 1);
  const write = () => s.writes++;
  const store: Store & { state: MemoryState } = {
    state: s,
    async withTransaction(fn) {
      count("withTransaction");
      return fn(store);
    },
    async getWorkspaceByOrg(org) {
      count("getWorkspaceByOrg");
      return s.workspaces.find((w) => w.orgId === org) ?? null;
    },
    async getWorkspaceBySlug(slug) {
      count("getWorkspaceBySlug");
      return s.workspaces.find((w) => w.slug === slug.toLowerCase()) ?? null;
    },
    async upsertWorkspace(org, slug, name) {
      write();
      const w = s.workspaces.find((x) => x.orgId === org);
      if (w) {
        w.name = name;
        return w;
      }
      const row = { id: randomUUID(), orgId: org, slug, name };
      s.workspaces.push(row);
      return row;
    },
    async updateWorkspace(id, f) {
      const w = s.workspaces.find((x) => x.id === id);
      if (!w) throw new Error("workspace not found");
      const slug = f.slug?.toLowerCase();
      if (slug && s.workspaces.some((x) => x.id !== id && x.slug === slug))
        return { ok: false, error: "slug_taken" };
      write();
      if (slug) w.slug = slug;
      if (f.name) w.name = f.name;
      return { ok: true, workspace: { ...w } };
    },
    async getInstallation(id) {
      count("getInstallation");
      return s.installations.find((i) => i.installationId === id) ?? null;
    },
    async getInstallationDetachImpact(id) {
      count("getInstallationDetachImpact");
      const inst = s.installations.find(
        (i) => i.installationId === id && i.status !== "deleted",
      );
      if (!inst) return null;
      const repos = s.repos
        .filter((r) => r.installationId === id)
        .sort((a, b) => a.githubRepo.localeCompare(b.githubRepo))
        .map((r) => ({
          id: r.id,
          githubRepo: r.githubRepo,
          enabled: r.enabled,
        }));
      const repoIds = new Set(repos.map((r) => r.id));
      const serviceAccounts: InstallationDetachImpact["serviceAccounts"] = [];
      for (const account of s.serviceAccounts
        .filter(
          (a) => a.workspaceId === inst.workspaceId && repoIds.has(a.repoId),
        )
        .sort((a, b) => {
          const repoA = repos.find((r) => r.id === a.repoId)?.githubRepo ?? "";
          const repoB = repos.find((r) => r.id === b.repoId)?.githubRepo ?? "";
          return (
            repoA.localeCompare(repoB) || a.machineId.localeCompare(b.machineId)
          );
        })) {
        serviceAccounts.push({
          machineId: account.machineId,
          clientId: account.clientId,
          repoId: account.repoId,
          githubRepo: repos.find((r) => r.id === account.repoId)!.githubRepo,
          secrets: s.clientSecrets
            .filter((secret) => secret.machineId === account.machineId)
            .sort(
              (a, b) =>
                a.createdAt.localeCompare(b.createdAt) ||
                a.id.localeCompare(b.id),
            )
            .map(({ id, name, createdAt, lastUsedAt }) => ({
              id,
              name,
              createdAt,
              lastUsedAt,
            })),
        });
      }
      return {
        installationId: inst.installationId,
        accountLogin: inst.accountLogin,
        repos,
        serviceAccounts,
      };
    },
    async listInstallations(ws) {
      return s.installations.filter((i) => i.workspaceId === ws);
    },
    async linkInstallation(ws, inst) {
      const existing = s.installations.find(
        (i) => i.installationId === inst.installationId,
      );
      if (existing && existing.workspaceId !== ws.id) return "already_linked";
      write();
      if (existing) {
        Object.assign(existing, {
          accountLogin: inst.accountLogin,
          repositorySelection: inst.repositorySelection,
          htmlUrl: inst.htmlUrl,
          status: "active",
        });
      } else {
        s.installations.push({
          installationId: inst.installationId,
          workspaceId: ws.id,
          orgId: ws.orgId,
          accountId: inst.accountId,
          accountLogin: inst.accountLogin,
          accountType: inst.accountType,
          repositorySelection: inst.repositorySelection,
          htmlUrl: inst.htmlUrl,
          status: "active",
          lastSyncedAt: null,
          lastSyncError: null,
        });
      }
      return "ok";
    },
    async updateInstallation(id, f) {
      write();
      const i = s.installations.find((x) => x.installationId === id);
      if (i)
        Object.assign(
          i,
          Object.fromEntries(
            Object.entries(f).filter(([, v]) => v !== undefined),
          ),
        );
    },
    async setSyncResult(id, error) {
      write();
      const i = s.installations.find((x) => x.installationId === id);
      if (i)
        Object.assign(i, {
          lastSyncedAt: new Date().toISOString(),
          lastSyncError: error,
        });
    },
    async markInstallationDeleted(id) {
      write();
      const repoIds = new Set(
        s.repos.filter((r) => r.installationId === id).map((r) => r.id),
      );
      const machineIds = new Set(
        s.serviceAccounts
          .filter((a) => repoIds.has(a.repoId))
          .map((a) => a.machineId),
      );
      s.clientSecrets = s.clientSecrets.filter(
        (secret) => !machineIds.has(secret.machineId),
      );
      s.serviceAccounts = s.serviceAccounts.filter(
        (account) => !repoIds.has(account.repoId),
      );
      s.repos = s.repos.filter((r) => r.installationId !== id);
      const i = s.installations.find((x) => x.installationId === id);
      if (i) i.status = "deleted";
    },
    async detachInstallation(id) {
      write();
      const repoIds = new Set(
        s.repos.filter((r) => r.installationId === id).map((r) => r.id),
      );
      const machineIds = new Set(
        s.serviceAccounts
          .filter((a) => repoIds.has(a.repoId))
          .map((a) => a.machineId),
      );
      s.clientSecrets = s.clientSecrets.filter(
        (secret) => !machineIds.has(secret.machineId),
      );
      s.serviceAccounts = s.serviceAccounts.filter(
        (account) => !repoIds.has(account.repoId),
      );
      s.repos = s.repos.filter((r) => r.installationId !== id);
      s.installations = s.installations.filter((x) => x.installationId !== id);
    },
    async listRepos(id) {
      return s.repos.filter((r) => r.installationId === id);
    },
    async listWorkspaceRepos(ws) {
      return s.repos.filter(
        (r) =>
          r.workspaceId === ws &&
          (r.storageProvider === "managed_github" || r.installationId != null),
      );
    },
    async getRepo(id) {
      return (
        s.repos.find(
          (r) =>
            r.id === id &&
            (r.storageProvider === "managed_github" ||
              r.installationId != null),
        ) ?? null
      );
    },
    async getManagedRepo(workspaceId, repoSlug) {
      count("getManagedRepo");
      return (
        s.repos.find(
          (r) =>
            r.workspaceId === workspaceId &&
            r.storageProvider === "managed_github" &&
            r.repoSlug === repoSlug.toLowerCase(),
        ) ?? null
      );
    },
    async listByoRepos(filter = {}) {
      const rows = s.repos
        .filter((r) => r.storageProvider === "byo_github")
        .filter((r) => !filter.workspaceSlug || s.workspaces.find((w) => w.id === r.workspaceId)?.slug.toLowerCase() === filter.workspaceSlug.toLowerCase())
        .filter((r) => !filter.githubRepo || r.githubRepo.toLowerCase() === filter.githubRepo.toLowerCase())
        .map((r) => {
          const workspace = s.workspaces.find((w) => w.id === r.workspaceId)!;
          const installation = s.installations.find((i) => i.installationId === r.installationId);
          return {
            repo: r,
            workspace,
            installationStatus: installation?.status ?? null,
            serviceAccountCount: s.serviceAccounts.filter((a) => a.repoId === r.id).length,
            existingManagedSlugs: s.repos.filter((m) => m.workspaceId === r.workspaceId && m.storageProvider === "managed_github" && m.repoSlug).map((m) => m.repoSlug!),
          };
        })
        .sort((a, b) => a.workspace.slug.localeCompare(b.workspace.slug) || a.repo.githubRepo.localeCompare(b.repo.githubRepo));
      return rows;
    },
    async promoteByoRepoToManaged(input) {
      const r = s.repos.find((x) => x.id === input.repoId && x.storageProvider === "byo_github");
      if (!r) return null;
      const previousGithubRepoId =
        r.githubRepoId != null && r.githubRepoId > 0 ? r.githubRepoId : null;
      Object.assign(r, {
        storageProvider: "managed_github",
        installationId: null,
        private: true,
        repoSlug: input.repoSlug.toLowerCase(),
        storageOrg: input.storageOrg.toLowerCase(),
        storageInstallationId: input.storageInstallationId,
        storageRepoName: input.storageRepoName,
        storageRepoId: input.storageRepoId,
        migratedFromGithubRepoId:
          r.migratedFromGithubRepoId ?? previousGithubRepoId,
        githubRepo: `${input.storageOrg.toLowerCase()}/${input.storageRepoName}`,
        githubRepoId: input.storageRepoId,
        defaultBranch: input.defaultBranch,
        provisioningState: "ready",
        provisioningError: null,
      });
      write();
      return r;
    },
    async createManagedRepoPlaceholder(input) {
      write();
      const existing = s.repos.find(
        (r) =>
          r.workspaceId === input.workspaceId &&
          r.storageProvider === "managed_github" &&
          r.repoSlug === input.repoSlug.toLowerCase(),
      );
      if (existing) return existing;
      const row: RepoRecord = {
        id: randomUUID(),
        workspaceId: input.workspaceId,
        storageProvider: "managed_github",
        repoSlug: input.repoSlug.toLowerCase(),
        installationId: null,
        githubRepo: `${input.storageOrg.toLowerCase()}/${input.storageRepoName}`,
        githubRepoId: null,
        storageOrg: input.storageOrg.toLowerCase(),
        storageInstallationId: input.storageInstallationId,
        storageRepoName: input.storageRepoName,
        storageRepoId: null,
        migratedFromGithubRepoId: null,
        provisioningState: "provisioning",
        provisioningError: null,
        defaultBranch: input.defaultBranch ?? "main",
        private: true,
        enabled: false,
      };
      s.repos.push(row);
      return row;
    },
    async markManagedRepoProvisioning(id) {
      const r = s.repos.find(
        (x) => x.id === id && x.storageProvider === "managed_github",
      );
      if (!r) return null;
      r.provisioningState = "provisioning";
      r.provisioningError = null;
      r.enabled = false;
      write();
      return r;
    },
    async markManagedRepoReady(id, input) {
      const r = s.repos.find(
        (x) => x.id === id && x.storageProvider === "managed_github",
      );
      if (!r) return null;
      r.storageRepoId = input.storageRepoId;
      r.githubRepoId = input.storageRepoId;
      r.defaultBranch = input.defaultBranch;
      r.provisioningState = "ready";
      r.provisioningError = null;
      r.enabled = true;
      write();
      return r;
    },
    async markManagedRepoFailed(id, error) {
      const r = s.repos.find(
        (x) => x.id === id && x.storageProvider === "managed_github",
      );
      if (!r) return null;
      r.provisioningState = "failed";
      r.provisioningError = error.slice(0, 500);
      r.enabled = false;
      write();
      return r;
    },
    async countManagedReposByShard() {
      const m = new Map<number, number>();
      for (const r of s.repos)
        if (
          r.storageProvider === "managed_github" &&
          r.storageInstallationId != null
        )
          m.set(
            r.storageInstallationId,
            (m.get(r.storageInstallationId) ?? 0) + 1,
          );
      return m;
    },
    async upsertRepo(inst, repo, enabledIfNew) {
      const migrated = s.repos.find(
        (r) => r.migratedFromGithubRepoId === repo.githubRepoId,
      );
      if (migrated)
        return migrated.workspaceId === inst.workspaceId ? "ok" : "conflict";
      if (
        s.repos.some(
          (r) =>
            r.githubRepo === repo.githubRepo &&
            r.githubRepoId !== repo.githubRepoId,
        )
      )
        return "conflict";
      const byId = s.repos.find((r) => r.githubRepoId === repo.githubRepoId);
      if (byId && byId.installationId !== inst.installationId)
        return "conflict";
      write();
      if (byId)
        Object.assign(byId, {
          githubRepo: repo.githubRepo,
          defaultBranch: repo.defaultBranch,
          private: repo.private,
        });
      else
        s.repos.push({
          id: randomUUID(),
          workspaceId: inst.workspaceId,
          installationId: inst.installationId,
          githubRepo: repo.githubRepo,
          githubRepoId: repo.githubRepoId,
          defaultBranch: repo.defaultBranch,
          private: repo.private,
          enabled: enabledIfNew,
          storageProvider: "byo_github",
          repoSlug: null,
          storageOrg: null,
          storageInstallationId: null,
          storageRepoName: null,
          storageRepoId: null,
          migratedFromGithubRepoId: null,
          provisioningState: "ready",
          provisioningError: null,
        });
      return "ok";
    },
    async deleteRepos(ids) {
      write();
      const deleted = new Set(ids);
      const machineIds = new Set(
        s.serviceAccounts
          .filter((account) => deleted.has(account.repoId))
          .map((account) => account.machineId),
      );
      s.clientSecrets = s.clientSecrets.filter(
        (secret) => !machineIds.has(secret.machineId),
      );
      s.serviceAccounts = s.serviceAccounts.filter(
        (account) => !deleted.has(account.repoId),
      );
      s.repos = s.repos.filter((r) => !ids.includes(r.id));
    },
    async setRepoEnabled(id, enabled) {
      write();
      const r = s.repos.find((x) => x.id === id);
      if (r) r.enabled = enabled;
    },
    async registerServiceAccount(input) {
      count("registerServiceAccount");
      if (s.serviceAccounts.some((x) => x.machineId === input.machineId))
        throw new Error("machine already registered");
      s.serviceAccounts.push({
        ...input,
        clientId: `gfc_${randomBytes(16).toString("hex")}`,
      });
      write();
    },
    async ownsServiceAccount(input) {
      count("ownsServiceAccount");
      return s.serviceAccounts.some(
        (x) =>
          x.machineId === input.machineId &&
          x.workspaceId === input.workspaceId &&
          x.repoId === input.repoId,
      );
    },
    async unregisterServiceAccount(input) {
      count("unregisterServiceAccount");
      const before = s.serviceAccounts.length;
      s.serviceAccounts = s.serviceAccounts.filter(
        (x) =>
          !(
            x.machineId === input.machineId &&
            x.workspaceId === input.workspaceId &&
            x.repoId === input.repoId
          ),
      );
      // ON DELETE CASCADE (0004).
      if (s.serviceAccounts.length < before)
        s.clientSecrets = s.clientSecrets.filter(
          (c) => c.machineId !== input.machineId,
        );
      write();
    },
    async serviceAccountClientId(input) {
      return account(input)?.clientId ?? null;
    },
    async listClientSecrets(input) {
      if (!account(input)) return [];
      return s.clientSecrets
        .filter((c) => c.machineId === input.machineId)
        .map(({ id, name, createdBy, createdAt, lastUsedAt }) => ({
          id,
          name,
          createdBy,
          createdAt,
          lastUsedAt,
        }));
    },
    async addClientSecret(input) {
      count("addClientSecret");
      if (!account(input)) return null;
      if (
        s.clientSecrets.filter((c) => c.machineId === input.machineId).length >=
        input.max
      )
        return "limit";
      const row = {
        id: randomUUID(),
        machineId: input.machineId,
        name: input.name,
        secretHash: input.secretHash,
        createdBy: input.createdBy,
        createdAt: new Date().toISOString(),
        lastUsedAt: null,
      };
      s.clientSecrets.push(row);
      write();
      return { id: row.id, createdAt: row.createdAt };
    },
    async revokeClientSecret(input) {
      if (!account(input)) return false;
      const before = s.clientSecrets.length;
      s.clientSecrets = s.clientSecrets.filter(
        (c) => !(c.id === input.secretId && c.machineId === input.machineId),
      );
      write();
      return s.clientSecrets.length < before;
    },
    async findClientCredential(clientId) {
      const a = s.serviceAccounts.find((x) => x.clientId === clientId);
      const repo =
        a &&
        s.repos.find(
          (r) =>
            r.id === a.repoId && r.workspaceId === a.workspaceId && r.enabled,
        );
      const inst =
        repo &&
        (repo.storageProvider === "managed_github"
          ? true
          : s.installations.some(
              (i) =>
                i.installationId === repo.installationId &&
                i.status === "active" &&
                repo.githubRepoId != null,
            ));
      if (
        !a ||
        !repo ||
        !inst ||
        (repo.storageProvider === "managed_github" &&
          (repo.provisioningState !== "ready" || repo.storageRepoId == null))
      )
        return null;
      return {
        machineId: a.machineId,
        workspaceSlug: s.workspaces.find((w) => w.id === repo.workspaceId)?.slug,
        repo,
        secrets: s.clientSecrets
          .filter((c) => c.machineId === a.machineId)
          .map((c) => ({ id: c.id, secretHash: c.secretHash })),
      };
    },
    async touchClientSecret(secretId) {
      const c = s.clientSecrets.find((x) => x.id === secretId);
      if (c) c.lastUsedAt = new Date().toISOString();
    },
    async recordDelivery(id) {
      if (s.deliveries.has(id)) return false;
      s.deliveries.add(id);
      return true;
    },
  };
  return store;
}

/** Fake `fetch`: routes by "METHOD path" (path without origin, including query string). */
export type FakeRoute = (req: {
  method: string;
  path: string;
  headers: Record<string, string>;
  body: string | null;
}) =>
  | {
      status: number;
      body?: unknown;
      headers?: Record<string, string>;
    }
  | Promise<{
      status: number;
      body?: unknown;
      headers?: Record<string, string>;
    }>;

export function fakeFetch(
  routes: Record<string, FakeRoute>,
  log: {
    method: string;
    path: string;
    body: string | null;
    headers: Record<string, string>;
  }[] = [],
) {
  const fn = async (url: string, init: RequestInit = {}) => {
    const u = new URL(url);
    const method = (init.method ?? "GET").toUpperCase();
    const path = u.pathname + u.search;
    const headers = Object.fromEntries(new Headers(init.headers).entries());
    const body = typeof init.body === "string" ? init.body : null;
    log.push({ method, path, body, headers });
    const route =
      routes[`${method} ${path}`] ?? routes[`${method} ${u.pathname}`];
    if (!route)
      return new Response(JSON.stringify({ message: "Not Found" }), {
        status: 404,
      });
    const r = await route({ method, path, headers, body });
    return new Response(r.body === undefined ? null : JSON.stringify(r.body), {
      status: r.status,
      headers: r.headers,
    });
  };
  return Object.assign(fn, { log });
}
