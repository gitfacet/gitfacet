import Link from "next/link";
import { notFound } from "next/navigation";
import { ArrowLeft, GitBranch, Lock } from "lucide-react";
import Explorer from "@/app/explorer";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { ProvisionWorkspace } from "@/components/onboarding/provision-workspace";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { directoryName } from "@/lib/acl";
import { existingRepoCommands, repoCommandsFor } from "@/lib/commands";
import { isEmptyRepo, loadRepo, type RepoSource } from "@/lib/github";
import { githubApiUrl, gatewayUrl } from "@/lib/server/env";
import { readTokenForRepo } from "@/lib/server/github-token";
import { currentIdentity, currentSession } from "@/lib/server/session";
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
  searchParams,
}: {
  params: Promise<Params>;
  searchParams: Promise<{ path?: string; as?: string; view?: string }>;
}) {
  const [{ workspace: slug, repo: repoSlug }, sp] = await Promise.all([params, searchParams]);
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

  const [owner, name] = record.githubRepo.split("/", 2);
  let explorer: React.ReactNode = <p className="text-sm text-muted-foreground">Repository contents are temporarily unavailable.</p>;
  try {
    const source: RepoSource = {
      apiUrl: githubApiUrl(),
      owner,
      name,
      branch: record.defaultBranch,
      token: await readTokenForRepo(record),
    };
    const [data, identity] = await Promise.all([loadRepo(source), currentIdentity()]);
    const me = identity ? directoryName(data.model.org, identity.sub, identity.emails, identity.iss) : null;
    explorer = (
      <Explorer
        model={data.model}
        sha={data.sha}
        repo={{
          owner: workspace.slug,
          name: record.repoSlug,
          url: null,
          readerBase: managedReaderPath(workspace.slug, record.repoSlug),
          permissionsUrl: `/api/org/repos/${record.id}/permissions`,
        }}
        initialPath={sp.path ?? ""}
        initialAs={sp.as ?? ""}
        initialView={sp.view ?? ""}
        currentUser={me ?? ""}
      />
    );
  } catch {
    console.error("managed explorer: unavailable");
    try {
      const source: RepoSource = {
        apiUrl: githubApiUrl(),
        owner,
        name,
        branch: record.defaultBranch,
        token: await readTokenForRepo(record),
      };
      if (await isEmptyRepo(source)) explorer = <p className="text-sm text-muted-foreground">This repository is empty.</p>;
    } catch {
      // Keep the unavailable state.
    }
  }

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
        <Card>
          <CardHeader>
            <CardTitle>Clone with GitFacet</CardTitle>
            <CardDescription>Sign in once, then clone a filtered view.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2">
            {repoCommandsFor(gatewayUrl(), workspace.slug, record).map((command) => (
              <CopyCommand key={command} command={command} />
            ))}
          </CardContent>
        </Card>
        <Card>
          <CardHeader>
            <CardTitle>Start from an existing repository</CardTitle>
            <CardDescription>Connect an existing checkout to this workspace repository.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2">
            {existingRepoCommands(gatewayUrl(), workspace.slug, record).map((command) => (
              <CopyCommand key={command} command={command} />
            ))}
          </CardContent>
        </Card>
      </div>
      <div className="mt-6">{explorer}</div>
    </div>
  );
}
