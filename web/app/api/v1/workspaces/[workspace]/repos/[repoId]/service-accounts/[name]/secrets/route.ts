// /api/v1/workspaces/<slug>/repos/<id>/service-accounts/<name>/secrets: client secrets of a service account.
//   GET:    { clientId, secrets: [{ id, name, createdBy, createdAt, lastUsedAt }] }
//   POST:   { name } → { clientId, secret, info }. The secret is returned once, never stored nor logged.
//   DELETE: { secretId } → revokes that secret.
// Only the account's owner or a repository admin of the head may do any of it; 404 for anyone else.
import { apiJson } from "@/lib/api-v1-auth";
import { createClientSecret, listClientSecrets, revokeClientSecret } from "@/lib/client-credentials";
import { invalidBody, readApiBody } from "@/lib/server/api-v1-auth";
import { serviceAccountRoute, type ServiceAccountPath } from "@/lib/server/api-v1-ops";

export const dynamic = "force-dynamic";

type Ctx = { params: Promise<ServiceAccountPath> };

export async function GET(req: Request, { params }: Ctx) {
  return serviceAccountRoute(req, await params, async ({ deps, ownership, secrets, account, caller }) => {
    const out = await listClientSecrets(deps, ownership, secrets, { account, caller });
    return out.ok ? apiJson({ clientId: out.clientId, secrets: out.secrets }) : out;
  });
}

export async function POST(req: Request, { params }: Ctx) {
  return serviceAccountRoute(req, await params, async ({ deps, ownership, secrets, account, caller }) => {
    const body = await readApiBody(req);
    if (!body) return invalidBody();
    const out = await createClientSecret(deps, ownership, secrets, { account, name: body.name, caller });
    return out.ok ? apiJson({ clientId: out.clientId, secret: out.secret, info: out.info }, 201) : out;
  });
}

export async function DELETE(req: Request, { params }: Ctx) {
  return serviceAccountRoute(req, await params, async ({ deps, ownership, secrets, account, caller }) => {
    const body = await readApiBody(req);
    if (!body) return invalidBody();
    const out = await revokeClientSecret(deps, ownership, secrets, { account, secretId: body.secretId, caller });
    return out.ok ? apiJson({ ok: true }) : out;
  });
}
