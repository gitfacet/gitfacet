// /api/org/repos/[id]/identities/[name]/secrets — client secrets of a service account.
//   GET:    { clientId, secrets: [{ id, name, createdBy, createdAt, lastUsedAt }] }
//   POST:   { name } → { clientId, secret, info }. The secret is returned once, never stored nor logged.
//   DELETE: { secretId } → revokes that secret.
// Only the account's owner or a repository admin of the head may do any of it; anyone else, and any
// account bound to another workspace or repository, gets the same 404 as an unknown account.
import { createClientSecret, listClientSecrets, revokeClientSecret } from "@/lib/client-credentials";
import type { Failure } from "@/lib/identities-save";
import { checkOrigin } from "@/lib/org";
import { PUSH_FAILURE_TEXT } from "@/lib/permissions-edit";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { clientSecretStore, fail, noStore, readableRepo, serviceAccountOwnership } from "@/lib/server/repo-write";

export const dynamic = "force-dynamic";

type Ctx = { params: Promise<{ id: string; name: string }> };

async function context(req: Request, ctx: Ctx, write: boolean) {
  if (write && !checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return fail(403, "bad_origin", "Request refused (unexpected origin).");
  const { id, name } = await ctx.params;
  let account: string;
  try {
    account = decodeURIComponent(name);
  } catch {
    return fail(400, "invalid", "Malformed request");
  }
  if (!account || account.length > 80) return fail(400, "invalid", "Malformed request");
  const session = await currentSession();
  if (!session?.orgId) return fail(404, "not_found", "Not found");
  const caller = await currentIdentity();
  if (!caller) return fail(401, "unauthenticated", "Sign in again.");
  const target = await readableRepo(session.orgId, id, caller);
  if (target instanceof Response) return target;
  return { account, caller, deps: target.deps, ownership: serviceAccountOwnership(target.repo), secrets: clientSecretStore(target.repo) };
}

const failed = (out: Failure) => fail(out.status, out.error, out.message);

function unavailable(what: string, err: unknown) {
  console.error(`client secrets ${what}:`, (err as Error).message);
  return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
}

export async function GET(req: Request, ctx: Ctx) {
  const c = await context(req, ctx, false);
  if (c instanceof Response) return c;
  try {
    const out = await listClientSecrets(c.deps, c.ownership, c.secrets, { account: c.account, caller: c.caller });
    return out.ok ? noStore({ clientId: out.clientId, secrets: out.secrets }) : failed(out);
  } catch (err) {
    return unavailable("list", err);
  }
}

export async function POST(req: Request, ctx: Ctx) {
  const c = await context(req, ctx, true);
  if (c instanceof Response) return c;
  const body = (await req.json().catch(() => null)) as { name?: unknown } | null;
  try {
    const out = await createClientSecret(c.deps, c.ownership, c.secrets, { account: c.account, name: body?.name, caller: c.caller });
    return out.ok ? noStore({ clientId: out.clientId, secret: out.secret, info: out.info }, 201) : failed(out);
  } catch (err) {
    return unavailable("create", err);
  }
}

export async function DELETE(req: Request, ctx: Ctx) {
  const c = await context(req, ctx, true);
  if (c instanceof Response) return c;
  const body = (await req.json().catch(() => null)) as { secretId?: unknown } | null;
  try {
    const out = await revokeClientSecret(c.deps, c.ownership, c.secrets, { account: c.account, secretId: body?.secretId, caller: c.caller });
    return out.ok ? noStore({ ok: true }) : failed(out);
  } catch (err) {
    return unavailable("revoke", err);
  }
}
