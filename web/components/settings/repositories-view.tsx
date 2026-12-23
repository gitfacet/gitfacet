import Link from "next/link";
import { ExternalLink } from "lucide-react";
import { InstallationActions, RepoToggle } from "@/components/dashboard/actions";
import { RepoFacts } from "@/components/dashboard/dashboard-view";
import { Badge } from "@/components/ui/badge";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import type { OrgView } from "@/lib/org";
import { cn } from "@/lib/utils";
import { managedRepoName, managedRepoSettingsPath, workspacePath } from "@/lib/workspace-paths";

function since(iso: string | null): string {
  if (!iso) return "Never synced";
  const min = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60_000));
  if (min < 1) return "Synced just now";
  if (min < 60) return `Synced ${min} min ago`;
  const h = Math.round(min / 60);
  if (h < 48) return `Synced ${h} h ago`;
  return `Synced ${Math.round(h / 24)} days ago`;
}

/** Which repositories GitFacet serves, by where they are stored, and the GitHub accounts behind them. */
export function RepositoriesView({ slug, view }: { slug: string; view: OrgView }) {
  return (
    <>
      <Card>
        <CardHeader>
          <CardTitle>Repositories</CardTitle>
          <CardDescription>
            Choose which repositories GitFacet serves. Who can read or write what stays in each repository&apos;s .permissions files.
          </CardDescription>
          <CardAction>
            <a href="/api/github/install" className={cn(buttonVariants({ variant: "outline", size: "sm" }))}>Connect GitHub</a>
          </CardAction>
        </CardHeader>
      </Card>
      {view.managedRepos.length > 0 && (
        <Card>
          <CardHeader>
            <CardTitle>Managed storage</CardTitle>
            <CardDescription>Stored and served by GitFacet.</CardDescription>
          </CardHeader>
          <CardContent>
            <ul className="divide-y rounded-lg border">
              {view.managedRepos.map((repo) => {
                const name = managedRepoName(slug, repo.repoSlug);
                const ready = repo.provisioningState === "ready";
                return (
                  <li key={repo.id} className="flex items-center gap-3 px-3 py-2.5">
                    <div className="min-w-0 flex-1">
                      <span className="block truncate font-mono text-sm font-medium">{name}</span>
                      <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                        <RepoFacts repo={repo} />
                        {ready ? (
                          <Link href={managedRepoSettingsPath(slug, repo.repoSlug)} className="hover:text-foreground hover:underline">
                            GitHub backup
                          </Link>
                        ) : (
                          <Link href={workspacePath(slug)} className="hover:text-foreground hover:underline">
                            Setup not finished
                          </Link>
                        )}
                      </div>
                    </div>
                    {ready && <RepoToggle repoId={repo.id} enabled={repo.enabled} name={name} />}
                  </li>
                );
              })}
            </ul>
          </CardContent>
        </Card>
      )}
      {view.installations.map((inst) => (
        <Card key={inst.installationId}>
          <CardHeader>
            <CardTitle className="flex flex-wrap items-center gap-2">
              <span className="font-mono">{inst.accountLogin}</span>
              <Badge variant="outline">{inst.accountType === "Organization" ? "GitHub organization" : "Personal account"}</Badge>
              {inst.status === "suspended" && <Badge variant="destructive">Suspended</Badge>}
            </CardTitle>
            <CardDescription className="space-y-1">
              <span className="block">{inst.lastSyncError ? <span className="text-destructive">{inst.lastSyncError}</span> : since(inst.lastSyncedAt)}</span>
              <a href={inst.htmlUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 hover:underline">
                Manage on GitHub <ExternalLink className="size-3" />
              </a>
            </CardDescription>
            <CardAction>
              <InstallationActions installationId={inst.installationId} account={inst.accountLogin} />
            </CardAction>
          </CardHeader>
          <CardContent>
            {inst.repos.length === 0 ? (
              <p className="text-sm text-muted-foreground">No repositories in this installation.</p>
            ) : (
              <ul className="divide-y rounded-lg border">
                {inst.repos.map((repo) => (
                  <li key={repo.id} className="flex items-center gap-3 px-3 py-2.5">
                    <div className="min-w-0 flex-1">
                      <span className="block truncate font-mono text-sm font-medium">{repo.githubRepo}</span>
                      <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                        <RepoFacts repo={repo} />
                      </div>
                    </div>
                    <RepoToggle repoId={repo.id} enabled={repo.enabled} name={repo.githubRepo} />
                  </li>
                ))}
              </ul>
            )}
          </CardContent>
        </Card>
      ))}
    </>
  );
}
