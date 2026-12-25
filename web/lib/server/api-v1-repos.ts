import "server-only";
import { z } from "zod";
import { apiError, apiJson } from "@/lib/api-v1-auth";
import { BRANCH_RE } from "@/lib/github-sync";
import { issuer } from "@/lib/issuer";
import { handleProvisionRepoRequest } from "@/lib/managed-provisioning";
import { patchRepo } from "@/lib/org";
import { pullProtectionSettings } from "@/lib/pull-protection-settings";
import { PullError } from "@/lib/pull-store";
import { DEFAULT_MERGE_PROTECTION_POLICY } from "@/lib/pulls";
import { isManagedRepoSlug } from "@/lib/workspace-paths";
import { invalidBody, readApiBody } from "./api-v1-auth";
import type { WorkspaceCall, WorkspaceContext } from "./api-v1-workspaces";
import { auditRequest } from "./audit-request";
import { pgPool } from "./db";
import { storageClient, storageConfig } from "./github-storage";
import { deleteMergeProtection, listMergeProtections, loadMergeProtection, ownsWorkspaceRepo, saveMergeProtection } from "./pull-protection-settings";
import { getOrg, isOrgAdmin } from "./session";
import { store } from "./store";

const isRepoId = (id: string) => z.uuid().safeParse(id).success;

/** The request a browser route would have received: some helpers read their Origin and JSON body from it. */
function browserRequest(req: Request, { origin }: WorkspaceContext, body?: unknown, query = ""): Request {
  const url = new URL(req.url);
  url.search = query;
  return new Request(url, { method: req.method, headers: { origin, "Content-Type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });
}

/**
 * Creates a managed repository. Asking again for one that exists returns it with `created: false`, and
 * finishes a creation that failed halfway.
 */
export async function createRepo(req: Request, { caller, ctx }: WorkspaceCall): Promise<Response> {
  const body = await readApiBody(req);
  if (!body) return invalidBody();
  const { repoSlug, defaultBranch } = body;
  if (typeof repoSlug !== "string" || !isManagedRepoSlug(repoSlug)) {
    return apiError(400, "invalid_request", "Choose a repository name of lowercase letters, digits, dots, hyphens and underscores that GitFacet does not reserve.");
  }
  if (defaultBranch !== undefined && (typeof defaultBranch !== "string" || !BRANCH_RE.test(defaultBranch))) {
    return apiError(400, "invalid_request", "Choose a valid branch name.");
  }
  let config: ReturnType<typeof storageConfig>;
  let storage: ReturnType<typeof storageClient>;
  try {
    config = storageConfig();
    storage = storageClient();
  } catch {
    return apiError(503, "unavailable", "Managed storage is not configured.");
  }
  const workspace = await store.getWorkspaceByOrg(ctx.session.orgId!);
  const before = workspace && (await store.getManagedRepo(workspace.id, repoSlug));
  const provisioned = await handleProvisionRepoRequest(browserRequest(req, ctx, { repoSlug, defaultBranch }), {
    store,
    config,
    storage,
    currentSession: async () => ctx.session,
    currentIdentity: async () => ({ sub: caller.id, emails: [caller.email] }),
    getOrg,
    isOrgAdmin,
    appUrl: ctx.appUrl,
    issuerUrl: issuer(),
  });
  const answer = (await provisioned.json()) as { repo?: { id: string; repoSlug: string } };
  if (!answer.repo) {
    const retryAfter = provisioned.headers.get("Retry-After");
    return apiJson(answer, provisioned.status, retryAfter ? { "Retry-After": retryAfter } : {});
  }
  const created = before?.provisioningState !== "ready";
  if (created) {
    await auditRequest(req, ctx.session, { action: "repository.created", resourceType: "repository", resourceId: answer.repo.id, metadata: { repo_slug: answer.repo.repoSlug } });
  }
  return apiJson({ repo: answer.repo, created }, created ? 201 : 200);
}

/** Opens or closes a repository to Git and the reader: { enabled }. */
export async function updateRepo(req: Request, { ctx }: WorkspaceCall, repoId: string): Promise<Response> {
  if (!isRepoId(repoId)) return apiError(404, "not_found");
  const body = await readApiBody(req);
  if (!body) return invalidBody();
  const updated = await patchRepo({ ...ctx, store }, repoId, body);
  if (updated.status === 200) {
    await auditRequest(req, ctx.session, { action: "repository.updated", resourceType: "repository", resourceId: repoId, metadata: { enabled: body.enabled } });
  }
  return apiJson(updated.body, updated.status);
}

/**
 * Reads (GET), changes (PUT) or resets (DELETE) the merge protection of one repository. A PUT keeps
 * the current value of every setting it leaves out, or the default one when nothing was saved yet.
 */
export async function repoPullProtection(req: Request, { ctx }: WorkspaceCall, repoId: string): Promise<Response> {
  const { session } = ctx;
  const workspace = await store.getWorkspaceByOrg(session.orgId!);
  if (!workspace || !isRepoId(repoId)) return apiError(404, "not_found");
  try {
    let body: Record<string, unknown> | undefined;
    if (req.method === "PUT") {
      const changes = await readApiBody(req);
      if (!changes) return invalidBody();
      body = { ...((await loadMergeProtection(pgPool, workspace.id, repoId)) ?? DEFAULT_MERGE_PROTECTION_POLICY), ...changes, repoId };
    } else if (req.method === "DELETE") {
      body = { repoId };
    }
    const result = await pullProtectionSettings(browserRequest(req, ctx, body, `repoId=${repoId}`), {
      session,
      appUrl: ctx.appUrl,
      ownsRepo: (orgId, id) => ownsWorkspaceRepo(pgPool, orgId, id),
      read: (_orgId, id) => loadMergeProtection(pgPool, workspace.id, id),
      list: () => listMergeProtections(pgPool, workspace.id),
      async save(_orgId, id, policy, updatedBy) {
        await saveMergeProtection(pgPool, workspace.id, id, policy, updatedBy);
        await auditRequest(req, session, {
          action: "pull_protection.updated", resourceType: "repository", resourceId: id,
          metadata: { enabled: policy.enabled, protected_paths: policy.protectedPaths.length, require_third_party_approval: policy.requireThirdPartyApproval, require_green_ci: policy.requireGreenCi },
        });
      },
      async remove(_orgId, id) {
        await deleteMergeProtection(pgPool, workspace.id, id);
        await auditRequest(req, session, { action: "pull_protection.reset", resourceType: "repository", resourceId: id });
      },
    });
    return apiJson(result.body, result.status);
  } catch (error) {
    if (error instanceof PullError) return apiError(error.status, error.message);
    throw error;
  }
}
