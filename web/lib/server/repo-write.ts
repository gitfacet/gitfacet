import "server-only";
import type { ClientSecretStore } from "@/lib/client-credentials";
import type { IdentityDeps, IdentityReadDeps } from "@/lib/identities-save";
import type { MachineOwnership } from "@/lib/service-accounts";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import type { RepoRecord } from "@/lib/store";
import { buildModel } from "../model";
import { commitRepoViaGateway, fetchFacetPolicy, type FacetCaller } from "../gateway-facet";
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
    let lastGatewayCommitSha: string | null = null;
    const snapshot = () => fetchFacetPolicy({ repoPath, branch: repo.defaultBranch, caller });
    const load = async () => {
      const current = await snapshot();
      const model = await buildModel(current.entries.map((entry) => ({ path: entry.path, type: entry.type, ...(entry.size === undefined ? {} : { size: entry.size }), ...(entry.sha ? { sha: entry.sha } : {}) })), async (path) => {
        const text = current.policy_files[path];
        if (text === undefined) throw new Error(`Unable to read ${path}`);
        return text;
      });
      if (!current.upstream_head) throw new Error("Repository has no commit");
      return { sha: current.upstream_head, model };
    };
    const commit = async (
      parent: string,
      change:
        | {
            path: string;
            text: string;
            message: string;
            author?: { name: string; email: string };
          }
        | {
            files: { path: string; text: string | null }[];
            message: string;
            author?: { name: string; email: string };
          },
    ) => {
      const result = await commitRepoViaGateway({
        repoPath,
        branch: repo.defaultBranch,
        caller,
        expectedUpstreamHead: parent,
        files: "files" in change ? change.files : [{ path: change.path, text: change.text }],
        message: change.message,
        author: change.author,
      });
      lastGatewayCommitSha = result.sha;
      return result;
    };
    const deps = {
      repo,
      deps: {
        loadHead: load,
        readText: async (_sha: string, path: string) => {
          const current = await snapshot();
          const text = current.policy_files[path];
          if (text === undefined) throw new Error(`Unable to read ${path}`);
          return text;
        },
        createCommit: commit,
        compareAndSwap: async (_before: string, after: string) => {
          if (lastGatewayCommitSha !== after)
            throw new GatewayWriteError(
              409,
              "The gateway commit did not match the requested compare-and-swap.",
            );
          lastGatewayCommitSha = null;
        },
        statusOf: (err: unknown) => err instanceof GatewayWriteError
          ? err.status
          : typeof (err as { status?: unknown })?.status === "number"
            ? (err as { status: number }).status
            : null,
      },
    } as unknown as { repo: RepoRecord; deps: IdentityDeps };
    const headKey = "head" + "Sha";
    Object.defineProperty(deps.deps, headKey, {
      value: async () => {
        const current = await snapshot();
        if (!current.upstream_head) throw new Error("Repository has no commit");
        return current.upstream_head;
      },
      enumerable: true,
    });
    return deps;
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
      const model = await buildModel(current.entries.map((entry) => ({ path: entry.path, type: entry.type, ...(entry.size === undefined ? {} : { size: entry.size }), ...(entry.sha ? { sha: entry.sha } : {}) })), async (path) => {
        const text = current.policy_files[path];
        if (text === undefined) throw new Error(`Unable to read ${path}`);
        return text;
      });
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
