// GET /api/v1/workspaces/<slug>/repos: { workspace, installations, managedRepos }, for any member.
// POST { repoSlug, defaultBranch? }: creates a managed repository. Workspace admins only.
import { apiJson } from "@/lib/api-v1-auth";
import { listOrgRepos } from "@/lib/org";
import { createRepo } from "@/lib/server/api-v1-repos";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

type Context = { params: Promise<{ workspace: string }> };

export function GET(req: Request, { params }: Context) {
  return withApiWorkspace(req, params, "org:member", async ({ ctx }) => {
    const { body, status } = await listOrgRepos(ctx.session, store);
    return apiJson(body, status);
  });
}

export function POST(req: Request, { params }: Context) {
  return withApiWorkspace(req, params, "org:admin", (call) => createRepo(req, call));
}
