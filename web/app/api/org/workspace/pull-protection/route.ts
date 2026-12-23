import { pullProtectionSettings } from "@/lib/pull-protection-settings";
import { PullError } from "@/lib/pull-store";
import { deleteMergeProtection, listMergeProtections, loadMergeProtection, ownsWorkspaceRepo, saveMergeProtection } from "@/lib/server/pull-protection-settings";
import { auditRequest } from "@/lib/server/audit-request";
import { pgPool } from "@/lib/server/db";
import { currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

function response(body: unknown, status: number) {
  return Response.json(body, { status, headers: { "Cache-Control": "private, no-store" } });
}

async function handle(req: Request) {
  try {
    const session = await currentSession();
    const result = await pullProtectionSettings(req, {
      session,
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
        await auditRequest(req, session, {
          action: "pull_protection.updated", resourceType: "repository", resourceId: repoId,
          metadata: { enabled: policy.enabled, protected_paths: policy.protectedPaths.length, require_third_party_approval: policy.requireThirdPartyApproval, require_green_ci: policy.requireGreenCi },
        });
      },
      remove: async (orgId, repoId) => {
        const { rows } = await pgPool.query<{ id: string }>("SELECT id FROM workspaces WHERE org_id=$1", [orgId]);
        if (!rows[0]) throw new PullError(404, "not_found");
        await deleteMergeProtection(pgPool, rows[0].id, repoId);
        await auditRequest(req, session, { action: "pull_protection.reset", resourceType: "repository", resourceId: repoId });
      },
    });
    return response(result.body, result.status);
  } catch (error) {
    if (error instanceof PullError) return response({ error: error.message }, error.status);
    return response({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as PUT, handle as DELETE };
