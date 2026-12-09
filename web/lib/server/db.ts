import "server-only";
import { neon } from "@neondatabase/serverless";
import type { Workspace } from "@/lib/repo-token";

let client: ReturnType<typeof neon> | null = null;
function sql() {
  if (!client) {
    const url = process.env.DATABASE_URL;
    if (!url) throw new Error("DATABASE_URL is not set");
    client = neon(url);
  }
  return client;
}

export async function findWorkspaceByRepo(repo: string): Promise<Workspace | null> {
  const rows = (await sql()`
    SELECT w.id, w.clerk_org_id, w.slug, r.github_repo, r.github_app_installation_id
    FROM workspace_repos r
    JOIN workspaces w ON w.id = r.workspace_id
    WHERE r.github_repo = ${repo}
    LIMIT 1
  `) as Record<string, unknown>[];
  const r = rows[0];
  if (!r) return null;
  return {
    id: r.id as string,
    clerkOrgId: r.clerk_org_id as string,
    slug: r.slug as string,
    githubRepo: r.github_repo as string,
    githubAppInstallationId: r.github_app_installation_id == null ? null : Number(r.github_app_installation_id),
  };
}
