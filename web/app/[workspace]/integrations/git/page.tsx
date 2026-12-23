import { notFound } from "next/navigation";
import { RepoPicker } from "@/components/integrations/repo-picker";
import { ConnectRepo } from "@/components/onboarding/connect-repo";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { repoConnectPlan } from "@/lib/commands";
import { appUrl } from "@/lib/server/auth";
import { gatewayUrl } from "@/lib/server/env";
import { myReadableRepos } from "@/lib/server/reader";
import { workspaceAccess } from "@/lib/server/workspace";
import { repoDisplayName } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /<workspace>/integrations/git: clone a repository the person can read, chosen with `?repo=<id>`. */
export default async function GitIntegrationPage({ params, searchParams }: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<{ repo?: string | string[] }>;
}) {
  const [{ workspace: slug }, sp] = await Promise.all([params, searchParams]);
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound();
  const { workspace } = access;
  // Only repositories the caller can read: an unknown or hidden id falls back to the first one.
  const repos = await myReadableRepos(workspace);
  const repo = repos.find((r) => r.id === sp.repo) ?? repos[0];

  return (
    <Card>
      <CardHeader>
        <CardTitle>Git</CardTitle>
        <CardDescription>
          Work on the files on your computer, by hand or with a coding agent. You sign in as yourself, and your clone only holds what you can read.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-6">
        {repo ? (
          <>
            <div className="space-y-1.5">
              <p className="text-sm font-medium">Repository</p>
              <RepoPicker repos={repos.map((r) => ({ id: r.id, name: repoDisplayName(workspace.slug, r) }))} selected={repo.id} />
            </div>
            <ConnectRepo plan={repoConnectPlan({ gateway: gatewayUrl(), workspaceSlug: workspace.slug, repo, appOrigin: appUrl() })} />
          </>
        ) : (
          <p className="text-sm text-muted-foreground">There is no repository you can read in this workspace yet. Ask a workspace admin to give you access.</p>
        )}
      </CardContent>
    </Card>
  );
}
