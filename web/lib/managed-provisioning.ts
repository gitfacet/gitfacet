import type { Store, RepoRecord } from "./store.ts";
import {
  StorageAppRejectedError,
  StorageForbiddenError,
  StorageRateLimitError,
  StorageValidationError,
  generateOpaqueRepoName,
  type StorageRepo,
} from "./github-storage.ts";
import {
  selectStorageShard,
  StoragePoolExhaustedError,
  type StorageConfig,
} from "./github-storage-config.ts";
import {
  deriveDirectoryUsername,
  planBootstrapFiles,
} from "./onboarding-bootstrap.ts";
import { slugify } from "./github-install.ts";

export const DEFAULT_MANAGED_REPO_SLUG = "workspace";
const MANAGED_SLUG_RE = /^[a-z0-9][a-z0-9._-]{0,99}$/;
const RESERVED_MANAGED_SLUGS = new Set([
  "settings",
  "integrations",
  "gh",
  "mcp",
]);

function isManagedSlug(value: string): boolean {
  return (
    MANAGED_SLUG_RE.test(value) &&
    !RESERVED_MANAGED_SLUGS.has(value) &&
    !value.includes("..") &&
    !value.endsWith(".git")
  );
}

export type ProvisioningDeps = {
  store: Store;
  config: Pick<StorageConfig, "shards">;
  storage: {
    createPrivateRepo(input: {
      installationId: number;
      org: string;
      repoName: string;
    }): Promise<StorageRepo>;
    getRepo(input: {
      installationId: number;
      org: string;
      repoName: string;
    }): Promise<StorageRepo>;
    seedManagedRepoInitialCommit(input: {
      installationId: number;
      org: string;
      repoName: string;
      branch: string;
      files: Record<string, string>;
      commitMessage: string;
      author?: { name: string; email: string };
    }): Promise<void>;
  };
  identity: { sub: string; emails: string[] };
  issuerUrl: string;
  username?: string;
  now?: () => number;
};

const inFlight = new Map<string, Promise<RepoRecord>>();

function provisioningError(error: unknown): string {
  if (error instanceof StoragePoolExhaustedError)
    return "storage pool exhausted";
  if (error instanceof StorageRateLimitError) return "storage rate limited";
  if (error instanceof StorageAppRejectedError) return "storage app rejected";
  if (error instanceof StorageForbiddenError) return "storage access forbidden";
  if (error instanceof StorageValidationError)
    return "storage validation failed";
  return "storage operation unavailable";
}

/** Provisions the opaque repository backing a workspace managed repository. */
export async function provisionWorkspaceManagedRepo(
  deps: ProvisioningDeps,
  input: { workspaceId: string; repoSlug?: string; defaultBranch?: string },
): Promise<RepoRecord> {
  const slug = input.repoSlug ?? DEFAULT_MANAGED_REPO_SLUG;
  if (!isManagedSlug(slug)) throw new StorageValidationError();
  const key = `${input.workspaceId}:${slug}`;
  const existing = inFlight.get(key);
  if (existing) return existing;

  const run = (async () => {
    let row = await deps.store.getManagedRepo(input.workspaceId, slug);
    if (row?.provisioningState === "ready") return row;
    if (row?.provisioningState === "failed")
      await deps.store.markManagedRepoProvisioning(row.id);
    if (!row) {
      const shard = selectStorageShard(
        deps.config.shards,
        await deps.store.countManagedReposByShard(),
      );
      row = await deps.store.createManagedRepoPlaceholder({
        workspaceId: input.workspaceId,
        repoSlug: slug,
        storageOrg: shard.org,
        storageInstallationId: shard.installationId,
        storageRepoName: generateOpaqueRepoName(deps.now?.()),
        defaultBranch: input.defaultBranch,
      });
    }
    if (!row.storageOrg || !row.storageInstallationId || !row.storageRepoName)
      throw new StorageValidationError();
    try {
      const githubRepo = await deps.storage.createPrivateRepo({
        installationId: row.storageInstallationId,
        org: row.storageOrg,
        repoName: row.storageRepoName,
      });
      if (
        !githubRepo.private ||
        githubRepo.full_name.toLowerCase() !==
          `${row.storageOrg}/${row.storageRepoName}`.toLowerCase()
      )
        throw new StorageValidationError();
      const username =
        deps.username ??
        deriveDirectoryUsername(deps.identity.emails[0] ?? null);
      const files = planBootstrapFiles({
        status: "empty_repo",
        identity: deps.identity,
        issuerUrl: deps.issuerUrl,
        username,
        isEmptyRepo: true,
      });
      const content = Object.fromEntries(
        files.map((file) => [file.path, file.text]),
      );
      await deps.storage.seedManagedRepoInitialCommit({
        installationId: row.storageInstallationId,
        org: row.storageOrg,
        repoName: row.storageRepoName,
        branch:
          githubRepo.default_branch || input.defaultBranch || row.defaultBranch,
        files: content,
        commitMessage: "Initialize workspace memory",
        author: deps.identity.emails[0]
          ? { name: username, email: deps.identity.emails[0] }
          : undefined,
      });
      return (
        (await deps.store.markManagedRepoReady(row.id, {
          storageRepoId: githubRepo.id,
          defaultBranch:
            githubRepo.default_branch ||
            input.defaultBranch ||
            row.defaultBranch,
        })) ?? row
      );
    } catch (error) {
      await deps.store
        .markManagedRepoFailed(row.id, provisioningError(error))
        .catch(() => undefined);
      throw error;
    }
  })();
  inFlight.set(key, run);
  try {
    return await run;
  } finally {
    inFlight.delete(key);
  }
}

export type ProvisionRequestDeps = Omit<
  ProvisioningDeps,
  "identity" | "issuerUrl"
> & {
  config: Pick<StorageConfig, "shards" | "mode">;
  currentSession(): Promise<{
    userId: string;
    orgId: string | null;
    orgRole: string | null;
  } | null>;
  currentIdentity(): Promise<{ sub: string; emails: string[] } | null>;
  getOrg(orgId: string): Promise<{ slug: string | null; name: string }>;
  isOrgAdmin?(userId: string, orgId: string): Promise<boolean>;
  appUrl?: string;
  issuerUrl?: string;
};

function requestJson(
  body: unknown,
  status = 200,
  extra?: Record<string, string>,
): Response {
  return Response.json(body, {
    status,
    headers: { "Cache-Control": "no-store, private", ...extra },
  });
}

/** Handles the authenticated managed-repository provisioning endpoint. */
export async function handleProvisionRepoRequest(
  req: Request,
  deps: ProvisionRequestDeps,
): Promise<Response> {
  try {
    if (deps.appUrl && req.headers.get("origin") !== deps.appUrl)
      return requestJson({ error: "forbidden" }, 403);
    const session = await deps.currentSession();
    if (
      !session?.orgId ||
      session.orgRole !== "org:admin" ||
      (deps.isOrgAdmin &&
        !(await deps.isOrgAdmin(session.userId, session.orgId)))
    )
      return requestJson({ error: "forbidden" }, 403);
    const identity = await deps.currentIdentity();
    if (!identity || (!identity.emails.length && !identity.sub))
      return requestJson({ error: "forbidden" }, 403);
    if (deps.config.mode === "disabled")
      return requestJson({ error: "unavailable" }, 503);
    const body = (await req.json().catch(() => ({}))) as {
      repoSlug?: unknown;
      defaultBranch?: unknown;
    };
    const repoSlug =
      body.repoSlug == null
        ? DEFAULT_MANAGED_REPO_SLUG
        : typeof body.repoSlug === "string" && isManagedSlug(body.repoSlug)
          ? body.repoSlug
          : null;
    if (!repoSlug) return requestJson({ error: "invalid_request" }, 400);
    const org = await deps.getOrg(session.orgId);
    const workspace = await deps.store.upsertWorkspace(
      session.orgId,
      slugify(org.slug ?? org.name, session.orgId),
      org.name,
    );
    const row = await provisionWorkspaceManagedRepo(
      { ...deps, identity, issuerUrl: deps.issuerUrl ?? "" },
      {
        workspaceId: workspace.id,
        repoSlug,
        defaultBranch:
          typeof body.defaultBranch === "string"
            ? body.defaultBranch
            : undefined,
      },
    );
    return requestJson({
      repo: {
        id: row.id,
        repoSlug: row.repoSlug,
        publicName: `${workspace.slug}/${row.repoSlug}`,
        defaultBranch: row.defaultBranch,
        private: row.private,
        enabled: row.enabled,
        provisioningState: row.provisioningState,
        provisioningError: row.provisioningError,
      },
    });
  } catch (error) {
    if (error instanceof StorageRateLimitError)
      return requestJson({ error: "unavailable" }, 503, {
        "Retry-After": String(error.retryAfterSec),
      });
    return requestJson({ error: "unavailable" }, 503);
  }
}
