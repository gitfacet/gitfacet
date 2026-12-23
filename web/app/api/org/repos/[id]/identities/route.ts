// POST /api/org/repos/[id]/identities — changes the repository's directory of identities
// (.org/identities.yaml) as one commit on the served branch, then moves the branch with a
// compare-and-swap. Body: { action: "add_user", name, email, admin } | { action: "add_member", name,
// userId, admin } | { action: "link_member", name, userId } | { action: "add_service", name, owner? } | { action: "add_users", people:
// [{ name, email }] } | { action: "remove", name }, with `preview: true` to get the diff without writing
// anything, or the `digest` of that preview to commit it. Only a repository admin of the head
// (admin on the root .permissions) may do it, whatever their workspace role: the server resolves it
// from the repository itself. People added by email get their account id (`sub`) when the workspace
// knows it: a member, or a pending invitation, which made the account.
import { IdentityError, parseRequest } from "@/lib/identities";
import { reviewedDigest } from "@/lib/commit-preview";
import { fromIdentityError, previewIdentityChange, previewRemoval, saveIdentityChange } from "@/lib/identities-save";
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { issuer } from "@/lib/issuer";
import { bindAccounts, memberChange } from "@/lib/people";
import { change as serviceChange, createServiceAccount, removeIdentity } from "@/lib/service-accounts";
import { currentIdentity, currentSession, machineClient, teamClient } from "@/lib/server/session";
import { githubWebUrl } from "@/lib/server/env";
import { store } from "@/lib/server/store";
import { repoPublicId } from "@/lib/workspace-paths";
import { fail, noStore, readableRepo, serviceAccountOwnership, writableRepo } from "@/lib/server/repo-write";

export const dynamic = "force-dynamic";

/** People added by email are written with their account id when the workspace knows it (lib/people.ts). */
async function withAccounts<R>(request: R, orgId: string): Promise<R> {
  const r = request as { action?: string };
  if (r.action !== "add_user" && r.action !== "add_users") return request;
  const team = teamClient();
  const [members, invitations] = await Promise.all([team.listMembers(orgId), team.listInvitations(orgId)]);
  return bindAccounts(request as never, { members, invitations }, issuer()) as R;
}

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id } = await ctx.params;
  const body = (await req.json().catch(() => null)) as { preview?: unknown } | null;
  const preview = body?.preview === true;
  const digest = reviewedDigest(body);
  let request;
  try {
    request = parseRequest(body, preview);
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
    const target = await readableRepo(session.orgId, id);
    if (target instanceof Response) return target;
    const { repo, deps } = target;
    try {
      const change =
        request.action === "add_member" || request.action === "link_member"
          ? memberChange(request, await teamClient().listMembers(session.orgId), issuer())
          : request.action === "add_service"
            ? serviceChange({ ...request, issuer: issuer() || undefined }, "") // the machine id is made on commit
            : await withAccounts(request, session.orgId);
      if (!change) return fail(404, "not_found", "This person isn't a member of the workspace.");
      const out = change.action === "remove" ? await previewRemoval(deps, { name: change.name, caller }) : await previewIdentityChange(deps, { change, caller });
      return out.ok ? noStore({ ...out.preview, branch: repo.defaultBranch }) : fail(out.status, out.error, out.message);
    } catch (err) {
      console.error("identities: preview unavailable");
      return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
    }
  }

  const target = await writableRepo(session.orgId, id, caller);
  if (target instanceof Response) return target;
  const { repo, deps } = target;
  const workspace = await store.getWorkspaceByOrg(session.orgId);
  const publicRepo = repoPublicId(workspace?.slug ?? "workspace", repo);

  try {
    const member = request.action === "add_member" || request.action === "link_member" ? memberChange(request, await teamClient().listMembers(session.orgId), issuer()) : undefined;
    if (member === null) return fail(404, "not_found", "This person isn't a member of the workspace.");
    const outcome =
      request.action === "add_service"
        ? await createServiceAccount(deps, machineClient(), serviceAccountOwnership(repo), {
            name: request.name,
            owner: request.owner,
            caller,
            label: `${publicRepo}:${request.name}`,
            issuer: issuer() || undefined,
            digest: digest!,
          })
        : request.action === "remove"
          ? await removeIdentity(deps, machineClient(), serviceAccountOwnership(repo), { name: request.name, digest: request.digest, caller })
          : await saveIdentityChange(deps, { change: request.action === "add_member" || request.action === "link_member" ? member! : await withAccounts(request, session.orgId), caller, digest: digest! });
    if (!outcome.ok) {
      if (outcome.status >= 409 && outcome.error !== "exists" && outcome.error !== "changed" && outcome.error !== "last_admin")
        console.error(`identities: save refused (${outcome.error}) on ${publicRepo}`);
      return fail(outcome.status, outcome.error, outcome.message);
    }
    return noStore({ commitSha: outcome.commitSha, commitUrl: repo.storageProvider === "managed_github" ? null : `${githubWebUrl()}/${repo.githubRepo}/commit/${outcome.commitSha}` });
  } catch (err) {
    if (err instanceof IdentityError) return fail(fromIdentityError(err).status, err.code, err.message);
    console.error("identities: unavailable");
    return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
  }
}
