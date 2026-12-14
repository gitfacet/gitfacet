// POST /api/org/repos/[id]/permissions — saves a folder's access from the explorer as one commit on the
// served branch. Body: { dir, baseText, inherit, grants: [{ principal, role }] }.
// The commit is built on the exact head whose rights were checked and the branch is moved with a
// compare-and-swap (lib/permissions-save.ts), so a concurrent push can never be overwritten or
// slip in between the check and the write.
import { InstallationTokenError } from "@/lib/github-app";
import { compareAndSwapBranch, createCommit, GitHubWriteError, headSha, loadRepo, type RepoSource } from "@/lib/github";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import { saveFolderAccess } from "@/lib/permissions-save";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { githubApiUrl, githubWebUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";

export const dynamic = "force-dynamic";

const json = (body: unknown, status = 200) => Response.json(body, { status, headers: { "Cache-Control": "no-store, private" } });
const fail = (status: number, error: string, message: string) => json({ error, message }, status);

function validDir(dir: unknown): dir is string {
  if (typeof dir !== "string" || dir.length > 1024) return false;
  if (dir === "") return true;
  const parts = dir.split("/");
  return parts[0] !== ".org" && parts.every((s) => s !== "" && s !== "." && s !== "..");
}

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  const body = (await req.json().catch(() => null)) as { dir?: unknown; baseText?: unknown } | null;
  if (!body || !validDir(body.dir) || !(body.baseText === null || typeof body.baseText === "string")) {
    return fail(400, "invalid", "Malformed request");
  }

  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const identity = await currentIdentity();
  if (!identity) return fail(401, "unauthenticated", "Sign in again to save.");

  const repo = await findOrgRepoById(session.orgId, id).catch(() => null);
  if (!repo || !repo.enabled) return fail(404, "not_found", "Not found");

  let src: RepoSource;
  try {
    const { token } = await tokens().repoToken(repo);
    const [owner, name] = repo.githubRepo.split("/");
    src = { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token };
  } catch (err) {
    const f: PushFailure = err instanceof InstallationTokenError && err.failure !== "unavailable" ? "no_write" : "unavailable";
    console.error("permissions: token:", (err as Error).message);
    return fail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
  }

  try {
    const outcome = await saveFolderAccess(
      {
        loadHead: () => loadRepo(src),
        headSha: () => headSha(src),
        createCommit: (parent, file) => createCommit(src, parent, file),
        compareAndSwap: (before, after) => compareAndSwapBranch(src, before, after),
        statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
      },
      { dir: body.dir, baseText: body.baseText as string | null, body, identity, branch: repo.defaultBranch },
    );
    if (!outcome.ok) {
      if (outcome.status >= 409) console.error(`permissions: save refused (${outcome.error}) on ${repo.githubRepo}`);
      return fail(outcome.status, outcome.error, outcome.message);
    }
    return json({
      commitSha: outcome.commitSha,
      commitUrl: `${githubWebUrl()}/${repo.githubRepo}/commit/${outcome.commitSha}`,
      path: outcome.path,
    });
  } catch (err) {
    console.error("permissions:", (err as Error).message);
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
