import "server-only";
import { InstallationTokenError } from "@/lib/github-app";
import {
  GitHubWriteError,
  headSha,
  loadRepo,
  rawText,
  type RepoSource,
} from "@/lib/github";
import type { ClientSecretStore } from "@/lib/client-credentials";
import type { IdentityDeps, IdentityReadDeps } from "@/lib/identities-save";
import type { MachineOwnership } from "@/lib/service-accounts";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import type { RepoRecord } from "@/lib/store";
import { gatewayUrl, githubApiUrl } from "./env";
import { readTokenForRepo } from "./github-token";
import { findOrgRepoById } from "./repo-access";
import { store } from "./store";
import { mintIdentityToken } from "./session";
import { gatewayCommit } from "../gateway-commit";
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
  caller: { sub: string; emails: string[] },
): Promise<{ repo: RepoRecord; deps: IdentityDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return fail(404, "not_found", "Not found");
  const workspace = await store.getWorkspaceByOrg(orgId).catch(() => null);
  if (!workspace) return fail(404, "not_found", "Not found");
  if (caller.emails.length === 0) {
    return fail(
      403,
      "forbidden",
      "Verify your email address before saving changes through the gateway.",
    );
  }
  let src: RepoSource;
  try {
    const token = await readTokenForRepo(repo);
    const identityToken = await mintIdentityToken(caller);
    const [owner, name] = repo.githubRepo.split("/");
    src = {
      apiUrl: githubApiUrl(),
      owner,
      name,
      branch: repo.defaultBranch,
      token,
    };
    let lastGatewayCommitSha: string | null = null;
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
            files: { path: string; text: string | null; blob?: string }[];
            message: string;
            author?: { name: string; email: string };
          },
    ) => {
      const result = await gatewayCommit({
        gateway: gatewayUrl(),
        workspaceSlug: workspace.slug,
        repo,
        branch: repo.defaultBranch,
        parent,
        token: identityToken,
        changes:
          "files" in change
            ? change.files
            : [{ path: change.path, text: change.text }],
        message: change.message,
        author: change.author,
        upstreamHead: () => headSha(src),
      });
      lastGatewayCommitSha = result.sha;
      return result;
    };
    return {
      repo,
      deps: {
        loadHead: () => loadRepo(src),
        readText: (sha, path) => rawText(src, sha, path),
        headSha: () => headSha(src),
        createCommit: commit,
        compareAndSwap: async (_before, after) => {
          if (lastGatewayCommitSha !== after)
            throw new GatewayWriteError(
              409,
              "The gateway commit did not match the requested compare-and-swap.",
            );
          const current = await headSha(src);
          if (current !== after)
            throw new GatewayWriteError(
              409,
              "The upstream branch changed after the gateway write.",
            );
          lastGatewayCommitSha = null;
        },
        statusOf: (err) =>
          err instanceof GatewayWriteError || err instanceof GitHubWriteError
            ? err.status
            : null,
      },
    };
  } catch (err) {
    const f: PushFailure =
      err instanceof InstallationTokenError && err.failure !== "unavailable"
        ? "no_write"
        : "unavailable";
    console.error("repo write: token unavailable");
    return fail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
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
): Promise<{ repo: RepoRecord; deps: IdentityReadDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return fail(404, "not_found", "Not found");
  try {
    return { repo, deps: await readDepsFor(repo) };
  } catch (err) {
    console.error("repo read: token unavailable");
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}

/** Read-only GitHub access to a repository the caller has already been checked against. */
export async function readDepsFor(repo: RepoRecord): Promise<IdentityReadDeps> {
  const token = await readTokenForRepo(repo);
  const [owner, name] = repo.githubRepo.split("/");
  const src: RepoSource = {
    apiUrl: githubApiUrl(),
    owner,
    name,
    branch: repo.defaultBranch,
    token,
  };
  return {
    loadHead: () => loadRepo(src),
    readText: (sha, path) => rawText(src, sha, path),
    statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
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
