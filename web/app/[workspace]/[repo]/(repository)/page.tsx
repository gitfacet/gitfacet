import Link from "next/link";
import { notFound } from "next/navigation";
import { ArrowLeft, GitBranch, Lock } from "lucide-react";
import { BrowseRepo } from "@/components/workspace/browse-repo";
import { ConnectRepo } from "@/components/onboarding/connect-repo";
import { ProvisionWorkspace } from "@/components/onboarding/provision-workspace";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { repoConnectPlan } from "@/lib/commands";
import { appUrl } from "@/lib/server/auth";
import { gatewayUrl } from "@/lib/server/env";
import { cn } from "@/lib/utils";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { readerContextCore } from "@/lib/server/reader";
import { repoPublicId } from "@/lib/workspace-paths";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { workspaceAccess } from "@/lib/server/workspace";
import { managedReaderPath, managedRepoName, RESERVED_WORKSPACE_SECTIONS, workspacePath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Params = { workspace: string; repo: string };

function WorkspaceLink({ slug, name }: { slug: string; name: string }) {
  return (
    <Link href={workspacePath(slug)} className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
      <ArrowLeft className="size-4" />
      {name}
    </Link>
  );
}

export default async function ManagedRepoPage({
  params,
}: {
  params: Promise<Params>;
}) {
  const { workspace: slug, repo: repoSlug } = await params;
  if (RESERVED_WORKSPACE_SECTIONS.has(repoSlug.toLowerCase())) notFound();

  const access = await workspaceAccess(slug);
  if (access.kind === "none") notFound();
  if (access.kind === "switch") {
    return <ActivateWorkspace orgId={access.workspace.orgId} name={access.workspace.name} />;
  }

  const record = await findOrgManagedRepo(access.orgId, repoSlug);
  if (!record || !record.repoSlug) notFound();

  const workspace = access.workspace;
  const state = record.provisioningState ?? "ready";
  const admin = (await currentSession())?.orgRole === "org:admin";
  if (state !== "ready") {
    return (
      <main className="mx-auto max-w-3xl space-y-6 px-4 py-8">
        <WorkspaceLink slug={workspace.slug} name={workspace.name} />
        <h1 className="font-mono text-2xl font-semibold">{managedRepoName(workspace.slug, record.repoSlug)}</h1>
        {admin ? (
          <ProvisionWorkspace
            workspaceSlug={workspace.slug}
            repoSlug={record.repoSlug}
            initialState={state}
            initialError={record.provisioningError ?? null}
          />
        ) : (
          <div className="rounded-lg border bg-muted/30 p-4 text-sm text-muted-foreground">
            This repository is being prepared. Check back soon.
          </div>
        )}
      </main>
    );
  }

  if (!record.enabled) {
    return (
      <main className="mx-auto max-w-3xl space-y-4 px-4 py-8">
        <WorkspaceLink slug={workspace.slug} name={workspace.name} />
        <h1 className="font-mono text-2xl font-semibold">{managedRepoName(workspace.slug, record.repoSlug)}</h1>
        <p className="rounded-lg border bg-muted/30 p-4 text-sm text-muted-foreground">
          This repository is currently disabled by a workspace admin.
        </p>
      </main>
    );
  }

  let browsable = false;
  let browse: React.ReactNode = <p className="text-sm text-muted-foreground">Repository contents are temporarily unavailable.</p>;
  try {
    const identity = await currentIdentity();
    const ctx = identity ? await readerContextCore(identity, workspace.slug, repoPublicId(workspace.slug, record), { workspace, record }, undefined, { includeBranches: true }) : { kind: "none" as const };
    if (ctx.kind === "empty") {
      browse = <p className="text-sm text-muted-foreground">This repository is empty.</p>;
    } else if (ctx.kind !== "ok") {
      throw new Error("facet unavailable");
    } else {
      browsable = true;
      browse = <BrowseRepo href={managedReaderPath(workspace.slug, record.repoSlug)} defaultBranch={record.defaultBranch} branches={ctx.branches ?? []} />;
    }
  } catch {
    console.error("repository page: unavailable");
  }

  // The reader's sidebar carries these links. They stay here where it can't: on small screens, and when there is nothing to open.
  return (
    <div className="w-full">
      <div className="mx-auto max-w-4xl space-y-6 px-4 pt-6 sm:px-6">
        <WorkspaceLink slug={workspace.slug} name={workspace.name} />
        <h1 className="font-mono text-xl font-semibold">{managedRepoName(workspace.slug, record.repoSlug)}</h1>
        <p className="flex items-center gap-3 text-sm text-muted-foreground">
          <Lock className="size-3.5" />
          Private
          <GitBranch className="size-3.5" />
          {record.defaultBranch}
        </p>
        {browse}
        <div className={cn("flex gap-4 text-sm font-medium", browsable && "md:hidden")}>
          <Link className="hover:underline" href={`/${workspace.slug}/${record.repoSlug}/pulls`}>Pull requests</Link>
          <Link className="hover:underline" href={`/${workspace.slug}/${record.repoSlug}/secrets`}>Secrets</Link>
        </div>
        <Card id="connect">
          <CardHeader>
            <CardTitle>Connect with Git</CardTitle>
            <CardDescription>
              Install the <code className="font-mono">gfct</code> CLI once, sign in to connect Git, and clone your filtered view — with a coding agent
              or manually.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <ConnectRepo plan={repoConnectPlan({ gateway: gatewayUrl(), workspaceSlug: workspace.slug, repo: record, appOrigin: appUrl() })} />
          </CardContent>
        </Card>
      </div>
    </div>
  );
}
