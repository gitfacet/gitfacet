import { managedFlyAvailable } from "@/lib/fly-ci-config";
import { revalidatePath } from "next/cache";
import { query } from "@/lib/server/db";
import { headers } from "next/headers";
import { notFound } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button, buttonVariants } from "@/components/ui/button";
import { GeneralSettingsForm } from "@/components/settings/general-form";
import { CiRunnerForm } from "@/components/settings/ci-runner-form";
import { PullProtectionForm } from "@/components/settings/pull-protection-form";
import { ciRunnerConfig, readCiInstallation } from "@/lib/server/ci-runners";
import { listMergeProtections } from "@/lib/server/pull-protection-settings";
import { pgPool } from "@/lib/server/db";
import { gatewayUrl, githubWebUrl } from "@/lib/server/env";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings: the workspace's name and URL. */
export default async function GeneralSettingsPage({ params, searchParams }: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<{ ci_error?: string }>;
}) {
  const { workspace: slug } = await params;
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound();

  const { workspace, orgRole } = access;
  const admin = orgRole === "org:admin";
  const ci = admin ? ciRunnerConfig() : null;
  const runner = admin ? await readCiInstallation(workspace.orgId) : null;
  const ciSlug = process.env.GITHUB_CI_APP_SLUG;
  const ciOAuth = ci?.mode === "github" && Boolean(ciSlug && process.env.GITHUB_CI_APP_CLIENT_ID &&
    process.env.GITHUB_CI_APP_CLIENT_SECRET && process.env.GITHUB_STATE_SECRET);
  const host = process.env.APP_URL ? new URL(process.env.APP_URL).host : ((await headers()).get("host") ?? "");
  const installations = admin ? (await store.listInstallations(workspace.id)).filter((installation) => installation.status !== "deleted") : [];
  const protectionRepos = admin ? await store.listWorkspaceRepos(workspace.id) : [];
  const protectionRows = admin ? await listMergeProtections(pgPool, workspace.id) : [];
  const protectionByRepo = new Map(protectionRows.map((row) => [row.repoId, row.policy]));
  const backups = admin ? (await query<{
    repo_id: string; repo_slug: string; target_repo: string; last_error: string | null;
    last_success_at: Date | null; running: boolean; active: boolean; queued: boolean;
  }>(`SELECT b.repo_id, r.repo_slug, b.target_repo, b.last_error, b.last_success_at,
             coalesce(b.lease_until > now(), false) AS running,
             b.next_run_at <= now() OR b.next_run_at <= b.last_checked_at + interval '30 seconds' AS queued,
             i.status = 'active' AND i.backup_only AND i.account_login = split_part(b.target_repo, '/', 1)
               AND r.enabled AND r.private AND r.provisioning_state = 'ready' AND r.default_branch = 'main'
               AND r.migrated_from_github_repo_id = b.target_repo_id AS active
        FROM github_backups b JOIN workspace_repos r ON r.id = b.repo_id
        JOIN github_installations i ON i.installation_id = b.installation_id
       WHERE b.workspace_id = $1 ORDER BY r.repo_slug`, [workspace.id])).rows : [];

  async function retryBackup(form: FormData) {
    "use server";
    const caller = await workspaceAccess(slug);
    if (caller.kind !== "active" || caller.orgRole !== "org:admin" || caller.workspace.id !== workspace.id) return;
    await query(
      `UPDATE github_backups
          SET next_run_at = LEAST(next_run_at, GREATEST(now(), last_checked_at + interval '30 seconds'))
        WHERE workspace_id = $1 AND repo_id::text = $2 AND (lease_until IS NULL OR lease_until <= now())
          AND next_run_at > now()`,
      [caller.workspace.id, String(form.get("repo") ?? "")],
    );
    revalidatePath(`/${slug}/settings`);
  }
  const githubConfigured = [
    "GITHUB_APP_ID",
    "GITHUB_APP_SLUG",
    "GITHUB_APP_PRIVATE_KEY",
    "GITHUB_APP_CLIENT_ID",
    "GITHUB_APP_CLIENT_SECRET",
    "GITHUB_STATE_SECRET",
  ].every((key) => !!process.env[key]);

  return (
    <div className="space-y-6">
      <Card>
        <CardHeader>
          <CardTitle>General</CardTitle>
          <CardDescription>
            {admin ? "The workspace's name and the address of its pages and clone URLs." : "Only admins can change these settings."}
          </CardDescription>
        </CardHeader>
        <CardContent>
          <GeneralSettingsForm name={workspace.name} slug={workspace.slug} admin={admin} host={host} gateway={gatewayUrl()} />
        </CardContent>
      </Card>
      {admin && ci && (
        <Card>
          <CardHeader>
            <CardTitle>CI runners</CardTitle>
            <CardDescription>
              Each managed job runs in a fresh Fly microVM. Optionally connect your own GitHub organization for Actions billing.
              Its administrators can access runner workflows and logs.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <CiRunnerForm initial={runner ?? null} disabled={ci.mode === "disabled"} managed={managedFlyAvailable()}
              oauth={ciOAuth} connectionFailed={(await searchParams).ci_error === "connection_failed"}
              installUrl={ciSlug ? `${githubWebUrl()}/apps/${encodeURIComponent(ciSlug)}/installations/new` : undefined} />
          </CardContent>
        </Card>
      )}
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>Protected-path merges</CardTitle>
            <CardDescription>
              Opt in per repository to require a third-party approval and attested green CI before merging changes to policy paths.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <PullProtectionForm initial={protectionRepos.map((repo) => ({
              id: repo.id,
              name: repo.repoSlug ?? repo.githubRepo,
              policy: protectionByRepo.get(repo.id) ?? null,
            }))} />
          </CardContent>
        </Card>
      )}
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>GitHub backups</CardTitle>
            <CardDescription>
              Each backup receives the complete history of main, including restricted files and permissions.
              Everyone who can read the GitHub copy can see all of it. GitFacet never imports changes from the copy.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-sm">
            {backups.length === 0 && <p>No automatic backups configured. Connecting an account alone does not start a copy.</p>}
            {backups.map((backup) => (
              <div key={backup.repo_id} className="space-y-2 border-b pb-3">
                <p className="font-medium">{backup.repo_slug} → {backup.target_repo}</p>
                <p role="status">{!backup.active ? "Paused. Check the repository and GitHub installation." :
                  backup.running ? "Checking backup…" : backup.queued ? "Queued for backup" :
                  backup.last_error === "diverged" ? "The backup has different commits. Review both histories before retrying." :
                  backup.last_error === "identity" ? "Check the destination, owner, branch and private visibility." :
                  backup.last_error ? "Backup failed. GitFacet will retry automatically." :
                  backup.last_success_at ? "Backup verified" : "Waiting for the first check"}</p>
                <p className="text-muted-foreground">Last successful check: {backup.last_success_at?.toUTCString() ?? "None yet"}</p>
                <form action={retryBackup}>
                  <Button type="submit" name="repo" value={backup.repo_id} size="sm" variant="outline"
                    disabled={!backup.active || backup.running || backup.queued}>Check again</Button>
                </form>
              </div>
            ))}
            {githubConfigured ? (
              <a href="/api/github/install" className={buttonVariants({ variant: "outline", size: "sm" })}>
                Connect an existing GitHub organization
              </a>
            ) : (
              <p className="text-muted-foreground">GitHub integration is not configured on this server.</p>
            )}
            <p className="text-muted-foreground">
              {installations.length} GitHub account{installations.length === 1 ? "" : "s"} connected.
            </p>
          </CardContent>
        </Card>
      )}
    </div>
  );
}
