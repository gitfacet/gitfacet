import "server-only";
import { promisify } from "node:util";
import { execFile } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { InstallationTokenError } from "@/lib/github-app";
import { GitHubWriteError, headSha, loadRepo, rawText, type RepoSource } from "@/lib/github";
import type { ClientSecretStore } from "@/lib/client-credentials";
import type { IdentityDeps, IdentityReadDeps } from "@/lib/identities-save";
import type { MachineOwnership } from "@/lib/service-accounts";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import type { RepoRecord } from "@/lib/store";
import { gatewayUrl, githubApiUrl } from "./env";
import { tokens } from "./github-token";
import { findOrgRepoById } from "./repo-access";
import { store } from "./store";
import { mintIdentityToken } from "./session";
import { replicaName } from "../workspace-paths";

const execFileAsync = promisify(execFile);

/** An authenticated gateway write failed before GitHub could be touched by the web app. */
export class GatewayWriteError extends Error {
  status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = "GatewayWriteError";
    this.status = status;
  }
}

function gatewayStatus(output: string): number {
  if (/\b(401|403)\b|access denied|not authorized|refused|denied/i.test(output)) return 403;
  if (/\b(409)\b|fetch first|non-fast-forward|stale|conflict|rejected/i.test(output)) return 409;
  if (/\b(5\d\d)\b|unavailable|timed out|could not resolve|connection refused/i.test(output)) return 503;
  return 503;
}

function basicHeader(token: string): string {
  return `Authorization: Basic ${Buffer.from(`gitfacet-web:${token}`, "utf8").toString("base64")}`;
}

/** Environment passed to every authenticated Git subprocess. Git reads http.extraHeader through
 * the GIT_CONFIG_* environment protocol, not through a GIT_HTTP_EXTRAHEADER variable. */
export function gitEnvironment(auth?: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_TERMINAL_PROMPT: "0",
    ...(auth
      ? {
          GIT_CONFIG_COUNT: "1",
          GIT_CONFIG_KEY_0: "http.extraHeader",
          GIT_CONFIG_VALUE_0: auth,
        }
      : {}),
  };
}

type RunGit = (args: string[], cwd?: string, auth?: string) => Promise<{ stdout: string; stderr: string }>;

async function runGit(args: string[], cwd?: string, auth?: string): Promise<{ stdout: string; stderr: string }> {
  try {
    return await execFileAsync("git", args, {
      cwd,
      env: gitEnvironment(auth),
      maxBuffer: 8 * 1024 * 1024,
    });
  } catch (err) {
    const e = err as { stdout?: string; stderr?: string; message?: string };
    const output = `${e.stderr ?? ""}\n${e.stdout ?? ""}\n${e.message ?? ""}`;
    throw new GatewayWriteError(gatewayStatus(output), "The GitFacet gateway refused or could not complete the write.");
  }
}

type GatewayChange = { path: string; text: string | null };

export function ensureGatewayParent(expected: string, actual: string): void {
  if (expected !== actual) throw new GatewayWriteError(409, "The upstream branch changed while this write was being prepared.");
}

/**
 * Commits through the gateway's existing Git Smart HTTP receive-pack endpoint. The temporary
 * clone is the caller's filtered view, and the Basic password is the caller's short-lived OIDC
 * token. The gateway therefore performs the authoritative directory, path and push-policy checks.
 */
export async function gatewayCommit(
  input: {
  gateway: string;
  workspaceSlug: string;
  repo: RepoRecord;
  branch: string;
  parent: string;
  token: string;
  changes: GatewayChange[];
  message: string;
  author?: { name: string; email: string };
  upstreamHead: () => Promise<string>;
},
  deps: { runGit?: RunGit } = {},
): Promise<{ sha: string }> {
  const dir = await mkdtemp(join(tmpdir(), "gitfacet-web-write-"));
  const auth = basicHeader(input.token);
  const url = `${input.gateway}/${replicaName(input.workspaceSlug, input.repo.githubRepo)}.git`;
  const run = deps.runGit ?? runGit;
  try {
    ensureGatewayParent(input.parent, await input.upstreamHead());
    await run(["clone", "--branch", input.branch, "--single-branch", "--no-tags", url, dir], undefined, auth);
    for (const change of input.changes) {
      const path = join(dir, ...change.path.split("/"));
      if (change.text === null) {
        await rm(path, { force: true });
      } else {
        await writeFile(path, change.text, "utf8");
      }
    }
    await run(["config", "user.name", input.author?.name || "GitFacet"], dir);
    await run(["config", "user.email", input.author?.email || "gitfacet-web@localhost"], dir);
    await run(["add", "-A", "--", "."], dir);
    await run(["commit", "--no-verify", "-m", input.message], dir);
    // Check the upstream branch again immediately before the gateway push. A stale parent is a
    // conflict, never a successful overwrite of a concurrent GitHub edit.
    ensureGatewayParent(input.parent, await input.upstreamHead());
    await run(["push", "origin", `HEAD:refs/heads/${input.branch}`], dir, auth);
    const sha = await input.upstreamHead();
    if (!/^[0-9a-f]{40}$/.test(sha)) throw new GatewayWriteError(503, "The upstream did not return the updated branch head.");
    return { sha };
  } finally {
    await rm(dir, { recursive: true, force: true }).catch(() => {});
  }
}

export const noStore = (body: unknown, status = 200) => Response.json(body, { status, headers: { "Cache-Control": "no-store, private" } });
export const fail = (status: number, error: string, message: string) => noStore({ error, message }, status);

/**
 * A repository of the active organization with read access for previews and an authenticated
 * gateway-backed writer for post-bootstrap mutations. A repository of another organization,
 * disabled or unknown gets the same 404.
 */
export async function writableRepo(orgId: string, id: string, caller: { sub: string; emails: string[] }): Promise<{ repo: RepoRecord; deps: IdentityDeps } | Response> {
  const repo = await findOrgRepoById(orgId, id).catch(() => null);
  if (!repo || !repo.enabled) return fail(404, "not_found", "Not found");
  const workspace = await store.getWorkspaceByOrg(orgId).catch(() => null);
  if (!workspace) return fail(404, "not_found", "Not found");
  let src: RepoSource;
  try {
    const token = await tokens().readToken(repo);
    const identityToken = await mintIdentityToken(caller);
    const [owner, name] = repo.githubRepo.split("/");
    src = { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token };
    const commit = (
      parent: string,
      change:
        | { path: string; text: string; message: string; author?: { name: string; email: string } }
        | { files: { path: string; text: string | null }[]; message: string; author?: { name: string; email: string } },
    ) =>
      gatewayCommit({
        gateway: gatewayUrl(),
        workspaceSlug: workspace.slug,
        repo,
        branch: repo.defaultBranch,
        parent,
        token: identityToken,
        changes: "files" in change ? change.files : [{ path: change.path, text: change.text }],
        message: change.message,
        author: change.author,
        upstreamHead: () => headSha(src),
      });
    return {
      repo,
      deps: {
        loadHead: () => loadRepo(src),
        readText: (sha, path) => rawText(src, sha, path),
        headSha: () => headSha(src),
        createCommit: commit,
        compareAndSwap: async () => {},
        statusOf: (err) => (err instanceof GatewayWriteError || err instanceof GitHubWriteError ? err.status : null),
      },
    };
  } catch (err) {
    const f: PushFailure = err instanceof InstallationTokenError && err.failure !== "unavailable" ? "no_write" : "unavailable";
    console.error("repo write: token:", (err as Error).message);
    return fail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
  }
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
