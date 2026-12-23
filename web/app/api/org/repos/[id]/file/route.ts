// POST /api/org/repos/[id]/file — saves a file edited in the reader as one commit on the served branch.
// Body: { path, baseText, text, message }, with `preview: true` to get the diff without writing
// anything, or the `digest` of that preview to commit it. The caller's own rights on the path are
// resolved by the gateway before the file is read, whatever "View as" shows, and a file they can't
// read gets the same answer as a missing one. The gateway checks the push again as that person.
import { reviewedDigest } from "@/lib/commit-preview";
import { MAX_EDIT_BYTES } from "@/lib/file-edit";
import { parseFileSave, previewFileSave, saveFile, type FileSaveFailure } from "@/lib/file-save";
import { readLimited } from "@/lib/internal-api";
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { githubWebUrl } from "@/lib/server/env";
import { loadOwnFile } from "@/lib/server/reader";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { fail, noStore, writableRepo } from "@/lib/server/repo-write";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

/** Two texts, whose characters JSON may escape. */
const MAX_BODY = 8 * MAX_EDIT_BYTES;

const refused = ({ status, ok: _, ...body }: FileSaveFailure) => noStore(body, status);

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id } = await ctx.params;
  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const caller = await currentIdentity();
  if (!caller) return fail(401, "unauthenticated", "Sign in again to save.");

  // Only for someone signed in, and with a limit that holds without a Content-Length.
  const raw = await readLimited(req, MAX_BODY);
  if (raw === null) return fail(413, "too_large", "The text is too long to save here (more than 512 KiB).");
  let body: { preview?: unknown } | null = null;
  try {
    body = JSON.parse(new TextDecoder().decode(raw)) as { preview?: unknown } | null;
  } catch {
    // Refused as malformed below.
  }
  const change = parseFileSave(body);
  if (!change) return fail(400, "invalid", "Malformed request");
  const digest = reviewedDigest(body);
  if (body?.preview !== true && !digest) return fail(422, "invalid", "Review the changes before committing.");

  try {
    const repo = await findOrgRepoById(session.orgId, id);
    const workspace = await store.getWorkspaceByOrg(session.orgId);
    if (!repo || !workspace || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return fail(404, "not_found", "Not found");
    const load = () => loadOwnFile(caller, workspace, repo, change.path);

    if (body?.preview === true) {
      const out = await previewFileSave({ load }, change);
      // The message is already in the field above the diff.
      return out.ok ? noStore({ ...out.preview, message: "", branch: repo.defaultBranch }) : refused(out);
    }

    const target = await writableRepo(session.orgId, id, caller);
    if (target instanceof Response) return target;
    const { headSha, createCommit, statusOf } = target.deps;
    const out = await saveFile({ load, headSha, commit: createCommit, statusOf }, { ...change, digest: digest!, email: caller.emails[0] });
    if (!out.ok) return refused(out);
    return noStore({ commitSha: out.commitSha, commitUrl: repo.storageProvider === "managed_github" ? null : `${githubWebUrl()}/${repo.githubRepo}/commit/${out.commitSha}` });
  } catch {
    console.error("file save: unavailable");
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
