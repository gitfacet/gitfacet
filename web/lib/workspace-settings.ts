// Workspace settings: name and URL (slug). Admins of the active organization only; Origin is checked.
//
// The name lives in two places: the organization (shown by the workspace switcher) and our
// `workspaces` row (shown on pages). The organization is written first, so a failure there changes nothing.
// The slug only lives in `workspaces`; the gateway resolves it on every clone and fetch, so a new
// URL works immediately and the old one stops working.
import { checkOrigin, isAdmin, type ApiResult, type OrgSession } from "./org.ts";
import type { Store, WorkspaceRow } from "./store.ts";
import { slugProblem } from "./workspace-paths.ts";

export interface OrgNamer {
  rename(orgId: string, name: string): Promise<void>;
}

export type WorkspaceSettingsCtx = { session: OrgSession | null; origin: string | null; appUrl: string | undefined };

export const NAME_MAX = 64;

const err = (status: number, error: string, extra: Record<string, unknown> = {}): ApiResult => ({ status, body: { error, ...extra } });

/** Trimmed name, or `null` if it is empty, too long or has control characters. */
export function cleanName(raw: string): string | null {
  const name = raw.trim().replace(/\s+/g, " ");
  if (!name || name.length > NAME_MAX || /\p{Cc}/u.test(name)) return null;
  return name;
}

export async function updateWorkspaceSettings(
  ctx: WorkspaceSettingsCtx,
  body: unknown,
  store: Store,
  org: OrgNamer,
): Promise<ApiResult> {
  if (!checkOrigin(ctx.origin, ctx.appUrl)) return err(403, "bad_origin");
  if (!ctx.session?.orgId) return err(403, "forbidden");
  if (!isAdmin(ctx.session)) return err(403, "not_admin");

  const b = body as { slug?: unknown; name?: unknown } | null;
  if (b?.slug !== undefined && typeof b.slug !== "string") return err(400, "invalid_request");
  if (b?.name !== undefined && typeof b.name !== "string") return err(400, "invalid_request");

  const ws = await store.getWorkspaceByOrg(ctx.session.orgId);
  if (!ws) return err(404, "no_workspace");

  const fields: { slug?: string; name?: string } = {};
  if (typeof b?.slug === "string") {
    const slug = b.slug.trim();
    if (slug !== ws.slug) {
      const problem = slugProblem(slug);
      if (problem) return err(400, "invalid_slug", { reason: problem });
      fields.slug = slug;
    }
  }
  if (typeof b?.name === "string") {
    const name = cleanName(b.name);
    if (!name) return err(400, "invalid_name", { max: NAME_MAX });
    if (name !== ws.name) fields.name = name;
  }
  if (!fields.slug && !fields.name) return { status: 200, body: { workspace: publicWs(ws) } };

  // A taken slug is refused before anything is written, the organization included.
  if (fields.slug) {
    const other = await store.getWorkspaceBySlug(fields.slug);
    if (other && other.id !== ws.id) return err(409, "slug_taken");
  }
  if (fields.name) await org.rename(ctx.session.orgId, fields.name);
  const r = await store.updateWorkspace(ws.id, fields);
  if (!r.ok) return err(409, r.error);
  return { status: 200, body: { workspace: publicWs(r.workspace) } };
}

const publicWs = (w: WorkspaceRow) => ({ slug: w.slug, name: w.name });
