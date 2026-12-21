// POST /api/org/repos/[id]/groups — creates, changes or deletes a group (.org/groups/<name>.yaml) as
// one commit on the served branch, then moves the branch with a compare-and-swap. Body:
// { action: "create" | "update", name, members } | { action: "delete", name }, with `preview: true`
// to get the diff without writing anything, or the `digest` of that preview to commit it. Only a
// repository admin of the head (admin on the root .permissions) may do it, whatever their workspace
// role: the server resolves it from the repository itself, and the gateway checks the push again.
import { IdentityError } from "@/lib/identities";
import { reviewedDigest } from "@/lib/commit-preview";
import { parseGroupRequest, previewGroupChange, saveGroupChange } from "@/lib/groups-save";
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { githubWebUrl } from "@/lib/server/env";
import { fail, noStore, readableRepo, writableRepo } from "@/lib/server/repo-write";

export const dynamic = "force-dynamic";

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id } = await ctx.params;
  const body = (await req.json().catch(() => null)) as { preview?: unknown } | null;
  const preview = body?.preview === true;
  const digest = reviewedDigest(body);
  let change;
  try {
    change = parseGroupRequest(body);
  } catch (err) {
    if (err instanceof IdentityError) return fail(422, err.code, err.message);
    throw err;
  }

  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const caller = await currentIdentity();
  if (!caller) return fail(401, "unauthenticated", "Sign in again to save.");
  if (!preview && !digest) return fail(422, "invalid", "Review the changes before committing.");

  if (preview) {
    const target = await readableRepo(session.orgId, id, caller);
    if (target instanceof Response) return target;
    try {
      const out = await previewGroupChange(target.deps, { change, caller });
      return out.ok ? noStore({ ...out.preview, branch: target.repo.defaultBranch }) : fail(out.status, out.error, out.message);
    } catch (err) {
      console.error("groups: preview:", (err as Error).message);
      return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
    }
  }

  const target = await writableRepo(session.orgId, id, caller);
  if (target instanceof Response) return target;
  const { repo, deps } = target;
  try {
    const outcome = await saveGroupChange(deps, { change, caller, digest: digest! });
    if (!outcome.ok) {
      if (outcome.status >= 409 && !["exists", "changed", "last_admin", "invalid"].includes(outcome.error))
        console.error(`groups: save refused (${outcome.error}) on ${repo.githubRepo}`);
      return fail(outcome.status, outcome.error, outcome.message);
    }
    return noStore({ commitSha: outcome.commitSha, commitUrl: repo.storageProvider === "managed_github" ? null : `${githubWebUrl()}/${repo.githubRepo}/commit/${outcome.commitSha}` });
  } catch (err) {
    console.error("groups:", (err as Error).message);
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
