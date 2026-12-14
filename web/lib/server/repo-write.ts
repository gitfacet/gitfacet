import "server-only";
import { InstallationTokenError } from "@/lib/github-app";
import { compareAndSwapBranch, createCommitFiles, GitHubWriteError, headSha, loadRepo, rawText, type RepoSource } from "@/lib/github";
import type { ClientSecretStore } from "@/lib/client-credentials";
import type { IdentityDeps, IdentityReadDeps } from "@/lib/identities-save";
import type { MachineOwnership } from "@/lib/service-accounts";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import type { RepoRecord } from "@/lib/store";
import { githubApiUrl } from "./env";
import { tokens } from "./github-token";
import { findOrgRepoById } from "./repo-access";
import { store } from "./store";

export const noStore = (body: unknown, status = 200) => Response.json(body, { status, headers: { "Cache-Control": "no-store, private" } });
export const fail = (status: number, error: string, message: string) => noStore({ error, message }, status);

/**
 * A repository of the active organization, with a write token and the GitHub operations a commit
 * from the app needs. A repository of another organization, disabled or unknown gets the same 404.
 */
export async function writableRepo(orgId: string, id: string): Promise<{ repo: RepoRecord; deps: IdentityDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled) return fail(404, "not_found", "Not found");
  let src: RepoSource;
  try {
    const { token } = await tokens().repoToken(repo);
    const [owner, name] = repo.githubRepo.split("/");
    src = { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token };
  } catch (err) {
    const f: PushFailure = err instanceof InstallationTokenError && err.failure !== "unavailable" ? "no_write" : "unavailable";
    console.error("repo write: token:", (err as Error).message);
    return fail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
  }
  return {
    repo,
    deps: {
      loadHead: () => loadRepo(src),
      readText: (sha, path) => rawText(src, sha, path),
      headSha: () => headSha(src),
      createCommit: (parent, change) => createCommitFiles(src, parent, change),
      compareAndSwap: (before, after) => compareAndSwapBranch(src, before, after),
      statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
    },
  };
}

export function serviceAccountOwnership(repo: RepoRecord): MachineOwnership {
  const key = { workspaceId: repo.workspaceId, repoId: repo.id };
  return {
    register: (machineId) => store.registerServiceAccount({ ...key, machineId }),
    owns: (machineId) => store.ownsServiceAccount({ ...key, machineId }),
    unregister: (machineId) => store.unregisterServiceAccount({ ...key, machineId }),
  };
}

/** A repository reader for identity-token minting. It has no GitHub write operations. */
export async function readableRepo(orgId: string, id: string): Promise<{ repo: RepoRecord; deps: IdentityReadDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled) return fail(404, "not_found", "Not found");
  try {
    return { repo, deps: await readDepsFor(repo) };
  } catch (err) {
    console.error("repo read: token:", (err as Error).message);
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}

/** Read-only GitHub access to a repository the caller has already been checked against. */
export async function readDepsFor(repo: RepoRecord): Promise<IdentityReadDeps> {
  const token = await tokens().readToken(repo);
  const [owner, name] = repo.githubRepo.split("/");
  const src: RepoSource = { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token };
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
    clientId: (machineId) => store.serviceAccountClientId({ ...key, machineId }),
    list: (machineId) => store.listClientSecrets({ ...key, machineId }),
    add: (input) => store.addClientSecret({ ...key, ...input }),
    revoke: (machineId, secretId) => store.revokeClientSecret({ ...key, machineId, secretId }),
  };
}
