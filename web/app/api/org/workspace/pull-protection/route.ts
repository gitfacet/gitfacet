import { pullProtectionSettings } from "@/lib/pull-protection-settings";
import { PullError } from "@/lib/pull-store";
import { deleteMergeProtection, listMergeProtections, loadMergeProtection, ownsWorkspaceRepo, saveMergeProtection } from "@/lib/server/pull-protection-settings";
import { pgPool } from "@/lib/server/db";
import { currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

function response(body: unknown, status: number) {
  return Response.json(body, { status, headers: { "Cache-Control": "private, no-store" } });
}

async function handle(req: Request) {
  try {
    const result = await pullProtectionSettings(req, {
      session: await currentSession(),
      appUrl: process.env.APP_URL,
      ownsRepo: async (orgId, repoId) => ownsWorkspaceRepo(pgPool, orgId, repoId),
      read: async (orgId, repoId) => {
        const { rows } = await pgPool.query<{ id: string }>("SELECT id FROM workspaces WHERE org_id=$1", [orgId]);
        return rows[0] ? loadMergeProtection(pgPool, rows[0].id, repoId) : null;
      },
      list: async (orgId) => {
        const { rows } = await pgPool.query<{ id: string }>("SELECT id FROM workspaces WHERE org_id=$1", [orgId]);
        return rows[0] ? listMergeProtections(pgPool, rows[0].id) : [];
      },
      save: async (orgId, repoId, policy, updatedBy) => {
        const { rows } = await pgPool.query<{ id: string }>("SELECT id FROM workspaces WHERE org_id=$1", [orgId]);
        if (!rows[0]) throw new PullError(404, "not_found");
        await saveMergeProtection(pgPool, rows[0].id, repoId, policy, updatedBy);
      },
      remove: async (orgId, repoId) => {
        const { rows } = await pgPool.query<{ id: string }>("SELECT id FROM workspaces WHERE org_id=$1", [orgId]);
        if (!rows[0]) throw new PullError(404, "not_found");
        await deleteMergeProtection(pgPool, rows[0].id, repoId);
      },
    });
    return response(result.body, result.status);
  } catch (error) {
    if (error instanceof PullError) return response({ error: error.message }, error.status);
    return response({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as PUT, handle as DELETE };
