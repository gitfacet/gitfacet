// POST /api/org/repos/[id]/permissions — saves a folder's access from the reader's Permissions menu as one commit on the
// served branch. Body: { dir, baseText, inherit, grants: [{ principal, role }] }, with `preview: true`
// to get the diff without writing anything, or the `digest` of that preview to commit it.
// The commit is built on the exact head whose rights were checked and the branch is moved with a
// compare-and-swap (lib/permissions-save.ts), so a concurrent push can never be overwritten or
// slip in between the check and the write.
import { GitHubWriteError, loadRepo, type RepoSource } from "@/lib/github";
import { InstallationTokenError } from "@/lib/github-app";
import { reviewedDigest } from "@/lib/commit-preview";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import { previewFolderAccess, saveFolderAccess } from "@/lib/permissions-save";
import { checkOrigin } from "@/lib/org";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { githubApiUrl, githubWebUrl } from "@/lib/server/env";
import { readTokenForRepo } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { store } from "@/lib/server/store";
import { repoPublicId } from "@/lib/workspace-paths";
import { writableRepo } from "@/lib/server/repo-write";

export const dynamic = "force-dynamic";

const json = (body: unknown, status = 200) =>
  Response.json(body, {
    status,
    headers: { "Cache-Control": "no-store, private" },
  });
const fail = (status: number, error: string, message: string) =>
  json({ error, message }, status);

function validDir(dir: unknown): dir is string {
  if (typeof dir !== "string" || dir.length > 1024) return false;
  if (dir === "") return true;
  const parts = dir.split("/");
  return (
    parts[0] !== ".org" &&
    parts.every((s) => s !== "" && s !== "." && s !== "..")
  );
}

export async function POST(
  req: Request,
  ctx: { params: Promise<{ id: string }> },
) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) {
    return fail(403, "bad_origin", "Invalid origin");
  }
  const { id } = await ctx.params;
  const body = (await req.json().catch(() => null)) as {
    dir?: unknown;
    baseText?: unknown;
    preview?: unknown;
  } | null;
  if (
    !body ||
    !validDir(body.dir) ||
    !(body.baseText === null || typeof body.baseText === "string")
  ) {
    return fail(400, "invalid", "Malformed request");
  }
  const preview = body.preview === true;
  const digest = reviewedDigest(body);
  if (!preview && !digest)
    return fail(422, "invalid", "Review the changes before committing.");

  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const identity = await currentIdentity();
  if (!identity) return fail(401, "unauthenticated", "Sign in again to save.");

  const repo = await findOrgRepoById(session.orgId, id).catch(() => null);
  if (!repo || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return fail(404, "not_found", "Not found");
  const workspace = await store.getWorkspaceByOrg(session.orgId);
  const publicRepo = repoPublicId(workspace?.slug ?? "workspace", repo);

  const request = {
    dir: body.dir,
    baseText: body.baseText as string | null,
    body,
    identity,
    branch: repo.defaultBranch,
  };
  try {
    if (preview) {
      let src: RepoSource;
      try {
        const token = await readTokenForRepo(repo);
        const [owner, name] = repo.githubRepo.split("/");
        src = {
          apiUrl: githubApiUrl(),
          owner,
          name,
          branch: repo.defaultBranch,
          token,
        };
      } catch (err) {
        const f: PushFailure =
          err instanceof InstallationTokenError && err.failure !== "unavailable"
            ? "no_write"
            : "unavailable";
        console.error("permissions: token unavailable");
        return fail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
      }
      const out = await previewFolderAccess(
        {
          loadHead: () => loadRepo(src),
          statusOf: (err) =>
            err instanceof GitHubWriteError ? err.status : null,
        },
        request,
      );
      return out.ok
        ? json({ ...out.preview, branch: repo.defaultBranch })
        : fail(out.status, out.error, out.message);
    }
    const target = await writableRepo(session.orgId, id, identity);
    if (target instanceof Response) return target;
    const deps = {
      ...target.deps,
      createCommit: (
        parent: string,
        file: {
          path: string;
          text: string;
          message: string;
          author?: { name: string; email: string };
        },
      ) =>
        target.deps.createCommit(parent, {
          files: [{ path: file.path, text: file.text }],
          message: file.message,
          author: file.author,
        }),
    };
    const outcome = await saveFolderAccess(deps, {
      ...request,
      digest: digest!,
    });
    if (!outcome.ok) {
      if (outcome.status >= 409)
        console.error(
          `permissions: save refused (${outcome.error}) on ${publicRepo}`,
        );
      return fail(outcome.status, outcome.error, outcome.message);
    }
    return json({
      commitSha: outcome.commitSha,
      commitUrl: repo.storageProvider === "managed_github" ? null : `${githubWebUrl()}/${repo.githubRepo}/commit/${outcome.commitSha}`,
      path: outcome.path,
      ...(outcome.historyRewriteWarning
        ? {
            historyRewrite: true,
            historyRewriteWarning: outcome.historyRewriteWarning,
          }
        : {}),
    });
  } catch (err) {
    console.error("permissions: unavailable");
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
