// POST /api/org/repos/[id]/identities — changes the repository's directory of identities
// (.org/identities.yaml) as one commit on the served branch, then moves the branch with a
// compare-and-swap. Body: { action: "add_user", name, email, admin } | { action: "add_service", name,
// owner? } | { action: "remove", name }. Only a super-admin of the head (admin: true in the directory)
// may do it, whatever their workspace role: the server resolves it from the repository itself.
import { IdentityError, parseRequest } from "@/lib/identities";
import { fromIdentityError, saveIdentityChange } from "@/lib/identities-save";
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { clerkIssuer, createServiceAccount, removeIdentity } from "@/lib/service-accounts";
import { currentIdentity, currentSession, machineClient } from "@/lib/server/clerk";
import { githubWebUrl } from "@/lib/server/env";
import { fail, noStore, serviceAccountOwnership, writableRepo } from "@/lib/server/repo-write";

export const dynamic = "force-dynamic";

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id } = await ctx.params;
  let request;
  try {
    request = parseRequest(await req.json().catch(() => null));
  } catch (err) {
    if (err instanceof IdentityError) return fail(422, err.code, err.message);
    throw err;
  }

  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const caller = await currentIdentity();
  if (!caller) return fail(401, "unauthenticated", "Sign in again to save.");
  const target = await writableRepo(session.orgId, id);
  if (target instanceof Response) return target;
  const { repo, deps } = target;

  try {
    const outcome =
      request.action === "add_service"
        ? await createServiceAccount(deps, machineClient(), serviceAccountOwnership(repo), {
            name: request.name,
            owner: request.owner,
            caller,
            label: `${repo.githubRepo}:${request.name}`,
            issuer: clerkIssuer({ OIDC_ISSUER: process.env.OIDC_ISSUER, NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY: process.env.NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY }),
          })
        : request.action === "remove"
          ? await removeIdentity(deps, machineClient(), serviceAccountOwnership(repo), { name: request.name, caller })
          : await saveIdentityChange(deps, { change: request, caller });
    if (!outcome.ok) {
      if (outcome.status >= 409 && outcome.error !== "exists" && outcome.error !== "in_use" && outcome.error !== "last_admin")
        console.error(`identities: save refused (${outcome.error}) on ${repo.githubRepo}`);
      return fail(outcome.status, outcome.error, outcome.message);
    }
    return noStore({ commitSha: outcome.commitSha, commitUrl: `${githubWebUrl()}/${repo.githubRepo}/commit/${outcome.commitSha}` });
  } catch (err) {
    if (err instanceof IdentityError) return fail(fromIdentityError(err).status, err.code, err.message);
    console.error("identities:", (err as Error).message);
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
