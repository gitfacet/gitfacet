// POST /api/org/repos/[id]/identities/token — mints a short-lived machine JWT for a service
// account of the repository's directory. Body: { name, seconds } (900 or 3600). Only the account's
// owner or a repository admin of the head may mint one; anyone else gets the same 404 as for an unknown
// account. The token is returned once and never stored nor logged.
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { mintServiceToken } from "@/lib/service-accounts";
import { currentIdentity, currentSession, machineClient } from "@/lib/server/session";
import { fail, noStore, readableRepo, serviceAccountOwnership } from "@/lib/server/repo-write";

export const dynamic = "force-dynamic";

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id } = await ctx.params;
  const body = (await req.json().catch(() => null)) as { name?: unknown; seconds?: unknown } | null;
  if (!body || typeof body.name !== "string" || body.name.length > 80) return fail(400, "invalid", "Malformed request");

  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const caller = await currentIdentity();
  if (!caller) return fail(401, "unauthenticated", "Sign in again.");
  const target = await readableRepo(session.orgId, id, caller);
  if (target instanceof Response) return target;

  try {
    const out = await mintServiceToken(target.deps, machineClient(), serviceAccountOwnership(target.repo), { name: body.name, seconds: body.seconds, caller });
    if (!out.ok) return fail(out.status, out.error, out.message);
    return noStore({ token: out.token, expiresAt: out.expiresAt, name: out.name });
  } catch (err) {
    console.error("identities token:", (err as Error).message);
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
