// POST /api/org/repos/[id]/identities/removal — { name } → the diff of removing someone from the
// repository, and the digest to commit exactly that. Writes nothing. The diff is repository content:
// only a super-admin of the head gets it, resolved on the server from the repository itself.
import { previewRemoval } from "@/lib/identities-save";
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { fail, noStore, readableRepo } from "@/lib/server/repo-write";
import { currentIdentity, currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id } = await ctx.params;
  const body = (await req.json().catch(() => null)) as { name?: unknown } | null;
  if (typeof body?.name !== "string" || !body.name) return fail(422, "invalid", "Malformed request");
  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const caller = await currentIdentity();
  if (!caller) return fail(401, "unauthenticated", "Sign in again.");
  const target = await readableRepo(session.orgId, id);
  if (target instanceof Response) return target;
  try {
    const out = await previewRemoval(target.deps, { name: body.name, caller });
    return out.ok ? noStore(out.preview) : fail(out.status, out.error, out.message);
  } catch (err) {
    console.error("identities: removal preview:", (err as Error).message);
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
