import "server-only";
import type { ClientSecretStore } from "@/lib/client-credentials";
import type { IdentityDeps, IdentityReadDeps } from "@/lib/identities-save";
import type { MachineOwnership } from "@/lib/service-accounts";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import type { RepoRecord } from "@/lib/store";
import { buildModel } from "../model";
import { commitRepoViaGateway, fetchFacetPolicy, type FacetCaller, type FacetPolicyResponse } from "../gateway-facet";
import { findOrgRepoById } from "./repo-access";
import { gatewayRepoPath } from "../workspace-paths";
import { store } from "./store";
import { GatewayWriteError } from "./repo-write-git";

export { gatewayCommit } from "../gateway-commit";

export const noStore = (body: unknown, status = 200) =>
  Response.json(body, {
    status,
    headers: { "Cache-Control": "no-store, private" },
  });
export const fail = (status: number, error: string, message: string) =>
  noStore({ error, message }, status);

/**
 * A repository of the active organization with read access for previews and an authenticated
 * gateway-backed writer for post-bootstrap mutations. A repository of another organization,
 * disabled or unknown gets the same 404.
 */
export async function writableRepo(
  orgId: string,
  id: string,
  caller: FacetCaller,
): Promise<{ repo: RepoRecord; deps: IdentityDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return fail(404, "not_found", "Not found");
  if (caller.emails.length === 0) {
    return fail(
      403,
      "forbidden",
      "Verify your email address before saving changes through the gateway.",
    );
  }
  try {
    const workspace = await store.getWorkspaceByOrg(orgId);
    if (!workspace) return fail(404, "not_found", "Not found");
    const repoPath = gatewayRepoPath(workspace.slug, repo);
    const reader = await readDepsFor(repo, caller, repoPath);
    return {
      repo,
      deps: {
        ...reader,
        gatewayHead: async () => {
          const snapshot = await fetchFacetPolicy({ repoPath, branch: repo.defaultBranch, caller });
          if (!snapshot.upstream_head) throw new GatewayWriteError(409, "Repository has no commit");
          return snapshot.upstream_head;
        },
        commitAtHead: (parent, change) => commitRepoViaGateway({
          repoPath,
          branch: repo.defaultBranch,
          caller,
          expectedUpstreamHead: parent,
          files: change.files,
          message: change.message,
          author: change.author,
        }),
      },
    };
  } catch (err) {
    const status = (err as { status?: number }).status;
    if (status === 403) return fail(403, "no_write", PUSH_FAILURE_TEXT.no_write);
    if (status === 409) return fail(409, "conflict", PUSH_FAILURE_TEXT.conflict);
    console.error("repo write: gateway unavailable");
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}

export function serviceAccountOwnership(repo: RepoRecord): MachineOwnership {
  const key = { workspaceId: repo.workspaceId, repoId: repo.id };
  return {
    register: (machineId) =>
      store.registerServiceAccount({ ...key, machineId }),
    owns: (machineId) => store.ownsServiceAccount({ ...key, machineId }),
    unregister: (machineId) =>
      store.unregisterServiceAccount({ ...key, machineId }),
  };
}

/** A repository reader for identity-token minting. It has no GitHub write operations. */
export async function readableRepo(
  orgId: string,
  id: string,
  caller: FacetCaller,
  requireCompletePolicy = false,
): Promise<{ repo: RepoRecord; deps: IdentityReadDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return fail(404, "not_found", "Not found");
  try {
    const workspace = await store.getWorkspaceByOrg(orgId);
    if (!workspace) return fail(404, "not_found", "Not found");
    return { repo, deps: await readDepsFor(repo, caller, gatewayRepoPath(workspace.slug, repo), requireCompletePolicy) };
  } catch (err) {
    console.error("repo read: token unavailable");
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}

/** Read a caller-scoped gateway snapshot. CI must never infer absence from a partial policy. */
export async function readDepsFor(repo: RepoRecord, caller: FacetCaller, repoPath = repo.githubRepo, requireCompletePolicy = false): Promise<IdentityReadDeps> {
  const snapshot = () => fetchFacetPolicy({ repoPath, branch: repo.defaultBranch, caller, requireCompletePolicy });
  return {
    loadHead: async () => {
      const current = await snapshot();
      const model = await policyModel(current);
      if (!current.upstream_head) throw Object.assign(new Error("Repository has no commit"), { status: 409 });
      return { sha: current.upstream_head, model };
    },
    readText: async (sha, path) => {
      const current = await snapshot();
      if (current.upstream_head !== sha) throw new GatewayWriteError(409, "Repository changed");
      const text = current.policy_files[path];
      if (text === undefined) throw new Error(`Unable to read ${path}`);
      return text;
    },
    statusOf: (err) => typeof (err as { status?: unknown })?.status === "number" ? (err as { status: number }).status : null,
  };
}

/** Client secrets of this repository's service accounts. */
export function clientSecretStore(repo: RepoRecord): ClientSecretStore {
  const key = { workspaceId: repo.workspaceId, repoId: repo.id };
  return {
    clientId: (machineId) =>
      store.serviceAccountClientId({ ...key, machineId }),
    list: (machineId) => store.listClientSecrets({ ...key, machineId }),
    add: (input) => store.addClientSecret({ ...key, ...input }),
    revoke: (machineId, secretId) =>
      store.revokeClientSecret({ ...key, machineId, secretId }),
  };
}

function policyModel(snapshot: FacetPolicyResponse) {
  return buildModel(snapshot.entries, async (path) => {
    const text = snapshot.policy_files[path];
    if (text === undefined) throw new Error(`Unable to read ${path}`);
    return text;
  });
}

/** CI decisions and workflow text must come from the same caller-scoped head. */
export async function readCiRepo(orgId: string, id: string, caller: FacetCaller, ciPushers: string[]) {
  const repo = await findOrgRepoById(orgId, id);
  if (!repo?.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return null;
  const workspace = await store.getWorkspaceByOrg(orgId);
  if (!workspace) return null;
  const snapshot = await fetchFacetPolicy({
    repoPath: gatewayRepoPath(workspace.slug, repo), branch: repo.defaultBranch, caller, ciPushers,
  });
  if (!snapshot.upstream_head || !snapshot.ci_jobs) return null;
  return { repo, model: await policyModel(snapshot), files: snapshot.policy_files, jobs: snapshot.ci_jobs };
}
