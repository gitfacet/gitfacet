import Link from "next/link";
import { notFound } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { BackupPanel, BackupSetup } from "@/components/settings/repo-backup-form";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { backupStatus, canExport, destinationChoices } from "@/lib/server/backup-settings";
import { githubWebUrl } from "@/lib/server/env";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { workspaceAccess } from "@/lib/server/workspace";
import { cn } from "@/lib/utils";
import { managedRepoName, workspacePath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /<workspace>/<repo>/settings: the GitHub backup of a managed repository, for workspace admins. */
export default async function RepoSettingsPage({ params }: { params: Promise<{ workspace: string; repo: string }> }) {
  const { workspace: slug, repo: repoSlug } = await params;
  const access = await workspaceAccess(slug);
  if (access.kind === "switch") return <ActivateWorkspace orgId={access.workspace.orgId} name={access.workspace.name} />;
  if (access.kind !== "active" || access.orgRole !== "org:admin") notFound();
  const { workspace, userId } = access;
  const repo = await findOrgManagedRepo(access.orgId, repoSlug);
  if (!repo?.repoSlug) notFound();
  const web = githubWebUrl().replace(/\/+$/, "");

  async function content() {
    const backup = await backupStatus(workspace.id, repo!.id);
    if (backup) return <BackupPanel backup={backup} url={`${web}/${backup.target}`} />;
    if (!repo!.enabled || repo!.provisioningState !== "ready") {
      return <p className="text-sm text-muted-foreground">Serve this repository from the workspace page first. A backup only runs while it is served.</p>;
    }
    let allowed: boolean;
    try {
      allowed = await canExport(workspace, repo!.id, userId);
    } catch {
      return <p className="text-sm text-muted-foreground">The repository&apos;s permissions couldn&apos;t be checked. Try again in a moment.</p>;
    }
    if (!allowed) {
      return (
        <p className="text-sm text-muted-foreground">
          A backup copies every file. Only a workspace admin who can read the whole repository can set one up, and some of it is restricted for you
          or has invalid permission files.
        </p>
      );
    }
    const { choices, accounts, incomplete } = await destinationChoices(workspace.id);
    if (!accounts.length) {
      return (
        <div className="space-y-3 text-sm">
          <p>Connect the GitHub account or organization that will hold the backup, then come back to this page.</p>
          <a href="/api/github/install" className={cn(buttonVariants({ variant: "outline", size: "sm" }))}>Connect GitHub</a>
        </div>
      );
    }
    const createUrl = `${web}/new?${new URLSearchParams({ owner: accounts[0], name: `${workspace.slug}-${repo!.repoSlug}-backup`, visibility: "private" })}`;
    return <BackupSetup repoId={repo!.id} choices={choices} incomplete={incomplete} createUrl={createUrl} />;
  }

  return (
    <main className="mx-auto w-full max-w-3xl space-y-6 px-4 py-8 sm:px-6">
      <div className="space-y-1">
        <Link href={workspacePath(workspace.slug)} className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:underline">
          <ArrowLeft className="size-3.5" />
          {workspace.name}
        </Link>
        <p className="font-mono text-sm">{managedRepoName(workspace.slug, repo.repoSlug)}</p>
        <h1 className="text-2xl font-semibold tracking-tight">Repository settings</h1>
      </div>
      <Card>
        <CardHeader>
          <CardTitle>GitHub backup</CardTitle>
          <CardDescription>
            GitFacet copies every commit on main to a private GitHub repository you own, a few minutes after each change. The copy is one-way: changes
            made on GitHub are never imported, so keep other people from writing to it.
          </CardDescription>
        </CardHeader>
        <CardContent>{await content()}</CardContent>
      </Card>
    </main>
  );
}
