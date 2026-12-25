// GET /api/v1/workspaces: the caller's workspaces. POST { name, slug }: creates one (uses up an enrollment).
import { apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { createWorkspace } from "@/lib/server/api-v1-workspaces";
import { listUserWorkspaces } from "@/lib/server/user-workspaces";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "onboarding", async ({ id }) => apiJson({ workspaces: await listUserWorkspaces(id) }));
}

export function POST(req: Request) {
  return withApiCaller(req, "onboarding", (caller) => createWorkspace(req, caller));
}
