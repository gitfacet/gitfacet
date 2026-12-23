import { managedFlyAvailable } from "@/lib/fly-ci-config";
import { revalidatePath } from "next/cache";
import { backupStatusText, lastBackupText } from "@/lib/backup-status";
import { listBackups, retryBackup as queueRetry } from "@/lib/backup-store";
import { headers } from "next/headers";
import { after } from "next/server";
import Link from "next/link";
import { notFound, redirect } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button, buttonVariants } from "@/components/ui/button";
import { GeneralSettingsForm } from "@/components/settings/general-form";
import { ciRunnerCopy } from "@/lib/ci-runner-copy";
import { CiRunnerForm } from "@/components/settings/ci-runner-form";
import { PullProtectionForm } from "@/components/settings/pull-protection-form";
import { ciRunnerConfig, readCiInstallation } from "@/lib/server/ci-runners";
import { listMergeProtections } from "@/lib/server/pull-protection-settings";
import { pgPool } from "@/lib/server/db";
import { gatewayUrl, githubWebUrl } from "@/lib/server/env";
import { backUpNow } from "@/lib/server/github-backup";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";
import { managedRepoSettingsPath, workspaceSettingsPath } from "@/lib/workspace-paths";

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
  if (!admin) redirect(workspaceSettingsPath(workspace.slug, "team")); // nothing here for members
  const ci = admin ? ciRunnerConfig() : null;
  const managed = admin && managedFlyAvailable();
  const runner = admin ? await readCiInstallation(workspace.orgId) : null;
  const ciSlug = process.env.GITHUB_CI_APP_SLUG;
  const ciOAuth = ci?.mode === "github" && Boolean(ciSlug && process.env.GITHUB_CI_APP_CLIENT_ID &&
    process.env.GITHUB_CI_APP_CLIENT_SECRET && process.env.GITHUB_STATE_SECRET);
  const host = process.env.APP_URL ? new URL(process.env.APP_URL).host : ((await headers()).get("host") ?? "");
  const installations = admin ? (await store.listInstallations(workspace.id)).filter((installation) => installation.status !== "deleted") : [];
  const protectionRepos = admin ? await store.listWorkspaceRepos(workspace.id) : [];
  const protectionRows = admin ? await listMergeProtections(pgPool, workspace.id) : [];
  const protectionByRepo = new Map(protectionRows.map((row) => [row.repoId, row.policy]));
  const backups = admin ? await listBackups(pgPool, workspace.id) : [];

  async function retryBackup(form: FormData) {
    "use server";
    const caller = await workspaceAccess(slug);
    if (caller.kind !== "active" || caller.orgRole !== "org:admin" || caller.workspace.id !== workspace.id) return;
    const repoId = String(form.get("repo") ?? "");
    if (!(await listBackups(pgPool, caller.workspace.id)).some((b) => b.repoId === repoId)) return;
    await queueRetry(pgPool, caller.workspace.id, repoId);
    after(() => backUpNow(repoId));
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
            <CardDescription>{ciRunnerCopy(managed, ci.mode === "disabled").description}</CardDescription>
          </CardHeader>
          <CardContent>
            <CiRunnerForm initial={runner ?? null} disabled={ci.mode === "disabled"} managed={managed}
              oauth={ciOAuth} connectionFailed={(await searchParams).ci_error === "connection_failed"}
              installUrl={ciSlug ? `${githubWebUrl()}/apps/${encodeURIComponent(ciSlug)}/installations/new` : undefined} />
          </CardContent>
        </Card>
      )}
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>Merge rules</CardTitle>
            <CardDescription>
              Opt in per repository to require approvals, resolved discussions and green checks before merging pull requests, with stricter rules for policy paths.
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
            {backups.length === 0 && <p>No automatic backups configured. Connecting an account alone does not start a copy. Set one up from GitHub backup, next to a repository in <Link href={workspaceSettingsPath(slug, "repositories")} className="underline underline-offset-4">Repositories</Link>.</p>}
            {backups.map((backup) => (
              <div key={backup.repoId} className="space-y-2 border-b pb-3">
                <p className="font-medium">
                  <Link href={managedRepoSettingsPath(slug, backup.repoSlug)} className="hover:underline">{backup.repoSlug}</Link> → {backup.target}
                </p>
                <p role="status">{backupStatusText(backup)}</p>
                <p className="text-muted-foreground">{lastBackupText(backup)}</p>
                <form action={retryBackup}>
                  <Button type="submit" name="repo" value={backup.repoId} size="sm" variant="outline"
                    disabled={!backup.active || backup.running || backup.queued}>Back up now</Button>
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
