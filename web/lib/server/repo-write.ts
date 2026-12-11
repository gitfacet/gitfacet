import "server-only";
import { InstallationTokenError } from "@/lib/github-app";
import { compareAndSwapBranch, createCommitFiles, GitHubWriteError, headSha, loadRepo, rawText, type RepoSource } from "@/lib/github";
import type { IdentityDeps } from "@/lib/identities-save";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import type { RepoRecord } from "@/lib/store";
import { githubApiUrl } from "./env";
import { tokens } from "./github-token";
import { findOrgRepoById } from "./repo-access";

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
