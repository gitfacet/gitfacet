import Link from "next/link";
import { BookOpen, ExternalLink, FolderGit2, GitBranch, Globe, KeyRound, Lock, Plus, Settings } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import type { OrgView } from "@/lib/org";
import { managedReaderPath, managedRepoName, managedRepoPath, managedRepoSettingsPath, readerPath, replicaName, replicaPath } from "@/lib/workspace-paths";
import { InstallationActions, RepoToggle } from "./actions";
import { ProvisionWorkspace } from "@/components/onboarding/provision-workspace";

export type Flash = { kind: "ok" | "info" | "error"; text: string } | null;

const ERRORS: Record<string, string> = {
  state: "The install link expired or isn't yours. Start again from here.",
  not_admin: "You need to be an admin of both this workspace and the chosen GitHub account.",
  already_linked: "This GitHub account is already connected to another workspace. Switch to that workspace, or disconnect the account there first.",
  none_found: "None of the GitHub installations you administer is available for this workspace.",
  app_permissions:
    "GitHub didn't let GitFacet check that you administer this organization: the GitFacet app is missing the \"Members: read\" permission, or the organization hasn't accepted it yet. An organization owner can accept it under the organization's Settings > GitHub Apps; then try again.",
  github_unavailable: "GitHub isn't responding. Try again in a moment.",
  no_write_access: "Your own GitHub account can't write to this repository, so you can't add yourself. If you're signed in to GitHub with another account, switch accounts there and verify again.",
  branch_protected: "Your GitHub account can't push directly to this repository's main branch (it is protected). Ask a GitHub admin of the repository, or add yourself through a pull request.",
  access_declined: "GitHub didn't confirm your access. Verify again to add yourself.",
  access_expired: "The GitHub check expired or isn't yours. Verify again.",
  not_configured: "The GitHub app isn't configured on this server yet.",
};

export function flashFrom(params: { connected?: string; github?: string; github_error?: string }): Flash {
  if (params.github_error) return { kind: "error", text: ERRORS[params.github_error] ?? "The installation didn't complete." };
  if (params.github === "requested")
    return { kind: "info", text: "Request sent to the GitHub account owner. Repositories will appear once they approve." };
  if (params.connected && /^[a-z0-9][a-z0-9_-]{0,38}$/.test(params.connected))
    return { kind: "ok", text: `GitHub account ${params.connected} connected.` };
  return null;
}

function since(iso: string | null): string {
  if (!iso) return "Never synced";
  const min = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60_000));
  if (min < 1) return "Synced just now";
  if (min < 60) return `Synced ${min} min ago`;
  const h = Math.round(min / 60);
  if (h < 48) return `Synced ${h} h ago`;
  return `Synced ${Math.round(h / 24)} days ago`;
}

export function DashboardView({ orgName, view, admin, flash }: { orgName: string; view: OrgView; admin: boolean; flash: Flash }) {
  const empty = view.installations.length === 0 && view.managedRepos.length === 0;
  return (
    <main className="mx-auto w-full max-w-4xl space-y-6 px-4 py-8 sm:px-6">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-end sm:justify-between">
        <div className="min-w-0 space-y-1">
          <p className="text-sm text-muted-foreground">Workspace</p>
          <h1 className="truncate text-2xl font-semibold tracking-tight">{orgName}</h1>
        </div>
      </div>

      {flash && (
        <div
          role={flash.kind === "error" ? "alert" : "status"}
          className={
            flash.kind === "error"
              ? "rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-3 text-sm text-destructive"
              : "rounded-lg border bg-muted px-4 py-3 text-sm"
          }
        >
          {flash.text}
        </div>
      )}

      {empty ? (
        <Card>
          <CardContent className="flex flex-col items-center gap-4 py-10 text-center">
            <FolderGit2 className="size-10 text-muted-foreground" />
            <div className="max-w-md space-y-1">
              <p className="font-medium">No repository yet</p>
              <p className="text-sm text-muted-foreground">
                Create a managed repository to get started. Optional GitHub connections can be added later from Workspace settings.
              </p>
            </div>
            {admin ? (
              <Link href="/onboarding" className={buttonVariants({ size: "lg" })}>Set up managed storage</Link>
            ) : (
              <p className="text-sm text-muted-foreground">Ask a workspace admin to set up the repository.</p>
            )}
          </CardContent>
        </Card>
      ) : (
        <>
        {view.managedRepos.length > 0 && (
          <Card>
            <CardHeader>
              <CardTitle>Managed storage</CardTitle>
              <CardDescription>Your repository, stored and served by GitFacet.</CardDescription>
            </CardHeader>
            <CardContent>
              <ul className="divide-y rounded-lg border">
                {view.managedRepos.map((repo) => {
                  const name = view.workspace ? managedRepoName(view.workspace.slug, repo.repoSlug) : repo.repoSlug;
                  const ready = repo.provisioningState === "ready";
                  const readerHref = view.workspace ? managedReaderPath(view.workspace.slug, repo.repoSlug) : "/";
                  const explorerHref = view.workspace ? managedRepoPath(view.workspace.slug, repo.repoSlug) : "/";
                  return (
                    <li key={repo.id} className="flex items-center gap-3 px-3 py-3">
                      <div className="min-w-0 flex-1">
                        {view.workspace && ready ? (
                          <Link
                            href={ready && repo.enabled ? readerHref : explorerHref}
                            className="block truncate font-mono text-sm font-medium hover:underline"
                          >
                            {name}
                          </Link>
                        ) : (
                          <span className="block truncate font-mono text-sm font-medium">{name}</span>
                        )}
                        <div className="mt-1 flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
                          <span>
                            <Lock className="mr-1 inline size-3" />
                            {repo.private ? "Private" : "Public"}
                          </span>
                          <span>
                            <GitBranch className="mr-1 inline size-3" />
                            {repo.defaultBranch}
                          </span>
                          {!ready && <Badge variant="secondary">{repo.provisioningState}</Badge>}
                          {ready && !repo.enabled && <span>Not served</span>}
                        </div>
                        {!ready && view.workspace && (
                          <div className="mt-3">
                            {admin ? (
                              <ProvisionWorkspace
                                workspaceSlug={view.workspace.slug}
                                repoSlug={repo.repoSlug}
                                initialState={repo.provisioningState}
                                initialError={repo.provisioningError}
                              />
                            ) : (
                              <p className="text-sm text-muted-foreground">Setting up repository…</p>
                            )}
                          </div>
                        )}
                      </div>
                      {view.workspace && ready && repo.enabled && (
                        <div className="flex items-center">
                          <Link
                            href={readerHref}
                            aria-label={`Read ${name}`}
                            title="Read the repository"
                            className={buttonVariants({ variant: "ghost", size: "icon" })}
                          >
                            <BookOpen />
                          </Link>
                          <Link
                            href={explorerHref}
                            aria-label={`Explore the permissions of ${name}`}
                            title="Permissions explorer"
                            className={buttonVariants({ variant: "ghost", size: "icon" })}
                          >
                            <KeyRound />
                          </Link>
                        </div>
                      )}
                      {admin && view.workspace && ready && (
                        <Link
                          href={managedRepoSettingsPath(view.workspace.slug, repo.repoSlug)}
                          aria-label={`Settings and backup of ${name}`}
                          title="Settings and backup"
                          className={buttonVariants({ variant: "ghost", size: "icon" })}
                        >
                          <Settings />
                        </Link>
                      )}
                      {admin && ready && <RepoToggle repoId={repo.id} enabled={repo.enabled} name={name} />}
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
                {inst.status === "suspended" ? <Badge variant="destructive">Suspended</Badge> : <Badge variant="secondary">Active</Badge>}
              </CardTitle>
              <CardDescription className="space-y-1">
                <span className="block">{inst.lastSyncError ? <span className="text-destructive">{inst.lastSyncError}</span> : since(inst.lastSyncedAt)}</span>
                <a href={inst.htmlUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 hover:underline">
                  Manage on GitHub <ExternalLink className="size-3" />
                </a>
              </CardDescription>
              {admin && (
                <CardAction>
                  <InstallationActions installationId={inst.installationId} account={inst.accountLogin} />
                </CardAction>
              )}
            </CardHeader>
            <CardContent>
              {inst.repos.length === 0 ? (
                <p className="text-sm text-muted-foreground">No repositories in this installation.</p>
              ) : (
                <ul className="divide-y rounded-lg border">
                  {inst.repos.map((r) => (
                    <li key={r.id} className="flex items-center gap-3 px-3 py-2.5">
                      <div className="min-w-0 flex-1">
                        <Link href={view.workspace ? (r.enabled ? readerPath : replicaPath)(view.workspace.slug, r.githubRepo) : "/"} className="block truncate font-mono text-sm font-medium hover:underline">
                          {view.workspace ? replicaName(view.workspace.slug, r.githubRepo) : r.githubRepo}
                        </Link>
                        <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                          <span className="inline-flex items-center gap-1">
                            {r.private ? <Lock className="size-3" /> : <Globe className="size-3" />}
                            {r.private ? "Private" : "Public"}
                          </span>
                          <span className="inline-flex items-center gap-1">
                            <GitBranch className="size-3" />
                            {r.defaultBranch}
                          </span>
                          {!r.enabled && <span>Not served</span>}
                        </div>
                      </div>
                      {view.workspace && r.enabled && (
                        <div className="flex items-center">
                          <Link
                            href={readerPath(view.workspace.slug, r.githubRepo)}
                            aria-label={`Read ${r.githubRepo}`}
                            title="Read the repository"
                            className={buttonVariants({ variant: "ghost", size: "icon" })}
                          >
                            <BookOpen />
                          </Link>
                          <Link
                            href={replicaPath(view.workspace.slug, r.githubRepo)}
                            aria-label={`Explore the permissions of ${r.githubRepo}`}
                            title="Permissions explorer"
                            className={buttonVariants({ variant: "ghost", size: "icon" })}
                          >
                            <KeyRound />
                          </Link>
                        </div>
                      )}
                      {admin && <RepoToggle repoId={r.id} enabled={r.enabled} name={r.githubRepo} />}
                    </li>
                  ))}
                </ul>
              )}
            </CardContent>
          </Card>
        ))}
        </>
      )}
      {admin && !empty && (
        <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Plus className="size-3" />
          The switch decides whether GitFacet serves a repository. Fine-grained rights stay in the .permissions files.
        </p>
      )}
    </main>
  );
}
