import { Suspense } from "react";
import Link from "next/link";
import { FolderGit2, GitBranch, Globe, Lock, Settings2, TriangleAlert } from "lucide-react";
import { RepoStats, RepoStatsPlaceholder } from "@/components/dashboard/repo-stats";
import { ProvisionWorkspace } from "@/components/onboarding/provision-workspace";
import { Badge } from "@/components/ui/badge";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { listedRepos, settingUp } from "@/lib/listed-repos";
import type { OrgView } from "@/lib/org";
import type { RepoRecord, WorkspaceRow } from "@/lib/store";
import { cn } from "@/lib/utils";
import { isManagedRepo, repoDisplayName, repoReaderPath, workspaceSettingsPath } from "@/lib/workspace-paths";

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

export function FlashNotice({ flash }: { flash: Flash }) {
  if (!flash) return null;
  return (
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
  );
}

/** Visibility and default branch of a repository. */
export function RepoFacts({ repo }: { repo: { private: boolean; defaultBranch: string } }) {
  return (
    <>
      <span className="inline-flex items-center gap-1">
        {repo.private ? <Lock className="size-3" /> : <Globe className="size-3" />}
        {repo.private ? "Private" : "Public"}
      </span>
      <span className="inline-flex items-center gap-1">
        <GitBranch className="size-3" />
        {repo.defaultBranch}
      </span>
    </>
  );
}

/**
 * The workspace's home, for admins: the repositories GitFacet serves, plus managed ones still being
 * set up. Which repositories are served is chosen in Settings > Repositories.
 */
export function DashboardView({ workspace, userId, repos, installations }: {
  workspace: WorkspaceRow;
  userId: string;
  repos: RepoRecord[];
  installations: OrgView["installations"];
}) {
  const shown = listedRepos(repos)
    .sort((a, b) => Number(isManagedRepo(b)) - Number(isManagedRepo(a)) || repoDisplayName(workspace.slug, a).localeCompare(repoDisplayName(workspace.slug, b)));
  const settingsHref = workspaceSettingsPath(workspace.slug, "repositories");
  const troubled = installations.filter((i) => i.status === "suspended" || i.lastSyncError);
  return (
    <main className="mx-auto w-full max-w-4xl space-y-6 px-4 py-8 sm:px-6">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-end sm:justify-between">
        <div className="min-w-0 space-y-1">
          <p className="text-sm text-muted-foreground">Workspace</p>
          <h1 className="truncate text-2xl font-semibold tracking-tight">{workspace.name}</h1>
        </div>
        {shown.length > 0 && (
          <Link href={settingsHref} className={cn(buttonVariants({ variant: "outline", size: "sm" }))}>
            <Settings2 />
            Manage repositories
          </Link>
        )}
      </div>

      {troubled.length > 0 && (
        <p role="status" className="flex items-center gap-2 rounded-lg border px-4 py-3 text-sm">
          <TriangleAlert className="size-4 shrink-0 text-destructive" />
          <span>
            GitHub connection needs attention: {troubled.map((i) => i.accountLogin).join(", ")}.{" "}
            <Link href={settingsHref} className="underline underline-offset-4">Check it in Settings</Link>
          </span>
        </p>
      )}

      {shown.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center gap-4 py-10 text-center">
            <FolderGit2 className="size-10 text-muted-foreground" />
            <div className="max-w-md space-y-1">
              <p className="font-medium">No repository served yet</p>
              <p className="text-sm text-muted-foreground">Choose which repositories GitFacet serves. They will appear here.</p>
            </div>
            <Link href={settingsHref} className={buttonVariants({ size: "lg" })}>Choose repositories</Link>
          </CardContent>
        </Card>
      ) : (
        <ul className="divide-y rounded-xl border">
          {shown.map((repo) => {
            const name = repoDisplayName(workspace.slug, repo);
            const pending = settingUp(repo);
            return (
              <li key={repo.id} className="flex flex-col gap-2 px-4 py-3 sm:flex-row sm:items-center sm:gap-6">
                <div className="min-w-0 flex-1">
                  {pending ? (
                    <span className="block truncate font-mono text-sm font-medium">{name}</span>
                  ) : (
                    <Link href={repoReaderPath(workspace.slug, repo)} className="block truncate font-mono text-sm font-medium hover:underline">
                      {name}
                    </Link>
                  )}
                  <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                    <RepoFacts repo={repo} />
                    {pending && <Badge variant="secondary">{repo.provisioningState}</Badge>}
                  </div>
                  {pending && (
                    <div className="mt-3">
                      <ProvisionWorkspace
                        workspaceSlug={workspace.slug}
                        repoSlug={repo.repoSlug ?? "workspace"}
                        initialState={repo.provisioningState!}
                        initialError={repo.provisioningError ?? null}
                      />
                    </div>
                  )}
                </div>
                {!pending && (
                  // Streamed: the gateway answers for each repository, and must not hold up the list.
                  <Suspense fallback={<RepoStatsPlaceholder />}>
                    <RepoStats workspace={workspace} repo={repo} userId={userId} />
                  </Suspense>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </main>
  );
}
