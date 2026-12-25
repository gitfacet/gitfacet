import "server-only";
import { apiJson } from "@/lib/api-v1-auth";
import { authHeaders } from "@/lib/client-ip";
import type { ApiResult } from "@/lib/org";
import type { TeamClient, TeamCtx } from "@/lib/team";
import type { WorkspaceCall } from "./api-v1-workspaces";
import { actingAs } from "./auth";
import { teamClient } from "./session";

/**
 * Runs a team change (lib/team.ts) through Better Auth as the bearer token's owner. Better Auth's hooks
 * record it in the audit log, like a change made in the browser (lib/audit-membership.ts).
 */
export async function changeTeam(req: Request, { caller, ctx }: WorkspaceCall, change: (ctx: TeamCtx, client: TeamClient) => Promise<ApiResult>): Promise<Response> {
  const headers = authHeaders(req.headers);
  // The token alone says who is calling.
  for (const name of ["cookie", "authorization"]) headers.delete(name);
  const { body, status } = await actingAs(caller.id, () => change(ctx, teamClient(async () => headers)));
  return apiJson(body, status);
}
