// Organization routes (§4.3.2): read by any member, write by `org:admin` only,
// always scoped to the active organization.
import type { InstallationRow, ProvisioningState, RepoRecord, Store } from "./store.ts";

export type OrgSession = { userId: string; orgId: string | null; orgRole: string | null };

export type ApiResult = { status: number; body: unknown };

const err = (status: number, error: string): ApiResult => ({ status, body: { error } });

/** Every mutating route verifies that `Origin` matches `APP_URL` exactly. */
export function checkOrigin(origin: string | null, appUrl: string | undefined): boolean {
  if (!origin || !appUrl) return false;
  try {
    return new URL(appUrl).origin === origin;
  } catch {
    return false;
  }
}

export const isAdmin = (s: OrgSession | null) => !!s?.orgId && s.orgRole === "org:admin";

export type ManagedRepoSummary = {
  id: string;
  storageProvider: "managed_github";
  repoSlug: string;
  defaultBranch: string;
  private: boolean;
  enabled: boolean;
  provisioningState: ProvisioningState;
  provisioningError: string | null;
};

type PublicRepo = Omit<RepoRecord, "workspaceId" | "storageOrg" | "storageRepoName" | "storageInstallationId" | "storageRepoId">;

export type OrgView = {
  workspace: { id: string; slug: string; name: string } | null;
  installations: (Omit<InstallationRow, "orgId" | "workspaceId"> & { repos: PublicRepo[] })[];
  managedRepos: ManagedRepoSummary[];
};

export async function loadOrgView(orgId: string, store: Store): Promise<OrgView> {
  const ws = await store.getWorkspaceByOrg(orgId);
  if (!ws) return { workspace: null, installations: [], managedRepos: [] };
  const [insts, repos] = await Promise.all([store.listInstallations(ws.id), store.listWorkspaceRepos(ws.id)]);
  return {
    workspace: { id: ws.id, slug: ws.slug, name: ws.name },
    managedRepos: repos
      .filter((r) => r.storageProvider === "managed_github" && !!r.repoSlug)
      .sort((a, b) => (a.repoSlug ?? "").localeCompare(b.repoSlug ?? ""))
      .map((r) => ({
        id: r.id,
        storageProvider: "managed_github" as const,
        repoSlug: r.repoSlug!,
        defaultBranch: r.defaultBranch,
        private: r.private,
        enabled: r.enabled,
        provisioningState: r.provisioningState ?? "ready",
        provisioningError: r.provisioningError ?? null,
      })),
    installations: insts
      .filter((i) => i.status !== "deleted")
      .map(({ orgId: _c, workspaceId: _w, ...i }) => ({
        ...i,
        repos: repos
          .filter((r) => r.storageProvider !== "managed_github" && r.installationId === i.installationId)
          .sort((a, b) => a.githubRepo.localeCompare(b.githubRepo))
          .map(({ workspaceId: _x, storageOrg: _so, storageRepoName: _sn, storageInstallationId: _si, storageRepoId: _sr, ...r }) => r),
      })),
  };
}

export async function listOrgRepos(session: OrgSession | null, store: Store): Promise<ApiResult> {
  if (!session?.orgId) return err(403, "forbidden");
  return { status: 200, body: await loadOrgView(session.orgId, store) };
}

async function ownedRepo(session: OrgSession, id: string, store: Store): Promise<RepoRecord | null> {
  if (!/^[0-9a-f-]{36}$/i.test(id)) return null;
  const ws = await store.getWorkspaceByOrg(session.orgId!);
  const repo = await store.getRepo(id);
  return ws && repo && repo.workspaceId === ws.id ? repo : null;
}

async function ownedInstallation(session: OrgSession, rawId: string, store: Store): Promise<InstallationRow | null> {
  if (!/^[0-9]{1,18}$/.test(rawId)) return null;
  const ws = await store.getWorkspaceByOrg(session.orgId!);
  const inst = await store.getInstallation(Number(rawId));
  return ws && inst && inst.workspaceId === ws.id && inst.status !== "deleted" ? inst : null;
}

export async function getOrgInstallationImpact(session: OrgSession | null, rawId: string, store: Store): Promise<ApiResult> {
  if (!session?.orgId) return err(403, "forbidden");
  if (!isAdmin(session)) return err(403, "not_admin");
  const installation = await ownedInstallation(session, rawId, store);
  if (!installation) return err(404, "not_found");
  const impact = await store.getInstallationDetachImpact(installation.installationId);
  if (!impact) return err(404, "not_found");
  return {
    status: 200,
    body: {
      ...impact,
      repoCount: impact.repos.length,
      serviceAccountCount: impact.serviceAccounts.length,
      secretCount: impact.serviceAccounts.reduce((total, account) => total + account.secrets.length, 0),
    },
  };
}

export type MutationCtx = {
  session: OrgSession | null;
  origin: string | null;
  appUrl: string | undefined;
  store: Store;
  purgeTenant?: (tenantId: string) => Promise<boolean>;
};

function guard(ctx: MutationCtx): ApiResult | null {
  if (!checkOrigin(ctx.origin, ctx.appUrl)) return err(403, "bad_origin");
  if (!ctx.session?.orgId) return err(403, "forbidden");
  if (!isAdmin(ctx.session)) return err(403, "not_admin");
  return null;
}

export async function patchRepo(ctx: MutationCtx, id: string, body: unknown): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  const enabled = (body as { enabled?: unknown } | null)?.enabled;
  if (typeof enabled !== "boolean") return err(400, "invalid_request");
  const repo = await ownedRepo(ctx.session!, id, ctx.store);
  if (!repo) return err(404, "not_found");
  if (enabled && repo.storageProvider === "managed_github" && repo.provisioningState !== "ready") return err(409, "not_ready");
  await ctx.store.setRepoEnabled(repo.id, enabled);
  return { status: 200, body: { id: repo.id, enabled } };
}

export async function syncOrgInstallation(
  ctx: MutationCtx,
  rawId: string,
  sync: (id: number) => Promise<unknown>,
): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  const inst = await ownedInstallation(ctx.session!, rawId, ctx.store);
  if (!inst) return err(404, "not_found");
  try {
    await sync(inst.installationId);
  } catch {
    return err(503, "github_unavailable");
  }
  return { status: 200, body: { ok: true } };
}

export async function detachOrgInstallation(
  ctx: MutationCtx,
  rawId: string,
  forgetTokens: (id: number) => void,
): Promise<ApiResult> {
  const g = guard(ctx);
  if (g) return g;
  const inst = await ownedInstallation(ctx.session!, rawId, ctx.store);
  if (!inst) return err(404, "not_found");
  await ctx.store.withTransaction((tx) => tx.detachInstallation(inst.installationId));
  forgetTokens(inst.installationId);
  if (ctx.purgeTenant) {
    try {
      await ctx.purgeTenant(inst.workspaceId);
    } catch {
      // Cache invalidation is best effort. The database detachment remains authoritative.
    }
  }
  return { status: 200, body: { ok: true } };
}
