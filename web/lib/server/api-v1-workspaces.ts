import "server-only";
import { apiError, apiJson, type ApiCaller } from "@/lib/api-v1-auth";
import { clientIP } from "@/lib/client-ip";
import { INVITE_ONLY_CODE, INVITE_ONLY_MESSAGE } from "@/lib/enrollment";
import { isUniqueConstraintError } from "@/lib/org-handle";
import { cleanName, NAME_MAX, updateWorkspaceSettings, type OrgNamer } from "@/lib/workspace-settings";
import { invalidBody, readApiBody, upgradedAuth } from "./api-v1-auth";
import { auditOrgAction } from "./audit-request";
import { appUrl, auth, runAuthPostWithEnrollmentRollback } from "./auth";
import { query } from "./db";
import { store } from "./store";
import { userWorkspace } from "./user-workspaces";

const slugTaken = () => apiError(409, "slug_taken", "That organization handle is already taken.");

/**
 * Creates a workspace through Better Auth, so that its hooks (lib/server/auth.ts) apply as they do in
 * the browser: handle rules, one enrollment used up per workspace, owner membership. The enrollment
 * is given back when the creation is refused after using it up.
 */
export async function createWorkspace(req: Request, caller: ApiCaller): Promise<Response> {
  const body = await readApiBody(req);
  if (!body) return invalidBody();
  const name = typeof body.name === "string" ? cleanName(body.name) : null;
  if (!name) return apiError(400, "invalid_name", `Enter a name of 1 to ${NAME_MAX} characters.`);
  const { slug } = body;
  if (typeof slug !== "string") return apiError(400, "invalid_slug", "Choose a valid organization handle.");

  let created: Response;
  try {
    created = await runAuthPostWithEnrollmentRollback(() => auth().api.createOrganization({ body: { name, slug, userId: caller.id }, asResponse: true }));
  } catch (err) {
    // Someone else took the handle between the check and the insert.
    if (isUniqueConstraintError(err)) return slugTaken();
    throw err;
  }
  const result = (await created.json().catch(() => null)) as { id?: string; code?: string; message?: string } | null;
  if (created.ok && result?.id) return apiJson({ workspace: await userWorkspace(caller.id, { id: result.id }), ...(await upgradedAuth(caller)) }, 201);
  if (created.status === 403) return apiError(403, INVITE_ONLY_CODE, INVITE_ONLY_MESSAGE);
  if (result?.code === "slug_taken" || result?.code === "ORGANIZATION_ALREADY_EXISTS") return slugTaken();
  if (result?.code === "invalid_slug") return apiError(400, "invalid_slug", result.message);
  throw new Error(`workspace creation answered ${created.status} ${result?.code ?? ""}`);
}

/** Better Auth's own rename needs a browser session; the caller's role is checked before this runs. */
const namer: OrgNamer = {
  async rename(orgId, name) {
    await query(`UPDATE "organization" SET name = $2 WHERE id = $1`, [orgId, name]);
  },
};

/** Changes the name or the handle of a workspace the caller administers. */
export async function updateWorkspace(req: Request, caller: ApiCaller, slug: string): Promise<Response> {
  const workspace = await userWorkspace(caller.id, { slug });
  if (!workspace) return apiError(404, "not_found");
  const body = await readApiBody(req);
  if (!body) return invalidBody();
  // The Origin check protects cookie sessions. A bearer token needs none, so ours is passed.
  const origin = new URL(appUrl()).origin;
  const updated = await updateWorkspaceSettings(
    { session: { userId: caller.id, orgId: workspace.id, orgRole: workspace.role }, origin, appUrl: origin },
    body,
    store,
    namer,
  );
  if (updated.status !== 200) return apiJson(updated.body, updated.status);
  const after = await userWorkspace(caller.id, { id: workspace.id });
  const changes = {
    ...(after && after.name !== workspace.name ? { name: { from: workspace.name, to: after.name } } : {}),
    ...(after && after.slug !== workspace.slug ? { slug: { from: workspace.slug, to: after.slug } } : {}),
  };
  if (Object.keys(changes).length) {
    await auditOrgAction(workspace.id, caller.id, clientIP(req.headers), { action: "workspace.updated", resourceType: "workspace", resourceId: workspace.id, metadata: changes });
  }
  return apiJson({ workspace: after });
}
