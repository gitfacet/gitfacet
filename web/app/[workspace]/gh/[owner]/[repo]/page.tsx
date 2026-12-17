import Link from "next/link";
import { notFound } from "next/navigation";
import { ArrowLeft, GitBranch, Lock, Globe } from "lucide-react";
import { ConnectRepo } from "@/components/onboarding/connect-repo";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { repoConnectPlan } from "@/lib/commands";
import { isEmptyRepo, loadRepo, type RepoSource } from "@/lib/github";
import { isValidRepo } from "@/lib/repo-token";
import { appUrl } from "@/lib/server/auth";
import { gatewayUrl, githubApiUrl, githubWebUrl } from "@/lib/server/env";
import { readTokenForRepo } from "@/lib/server/github-token";
import { findOrgRepo } from "@/lib/server/repo-access";
import { workspaceAccess } from "@/lib/server/workspace";
import {
  readerPath,
  replicaName,
  replicaPath,
  workspacePath,
} from "@/lib/workspace-paths";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import Explorer from "@/app/explorer";
import { directoryName } from "@/lib/acl";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { AddYourself } from "@/components/onboarding/add-yourself";
import { flashFrom } from "@/components/dashboard/dashboard-view";

export const dynamic = "force-dynamic";

/** /<workspace>/gh/<owner>/<repo>: the workspace's replica of a GitHub repository. */
export default async function ReplicaPage({
  params,
  searchParams,
}: {
  params: Promise<{ workspace: string; owner: string; repo: string }>;
  searchParams: Promise<{
    path?: string;
    as?: string;
    view?: string;
    setup?: string;
    github_error?: string;
  }>;
}) {
  const [{ workspace: slug, owner, repo }, sp] = await Promise.all([
    params,
    searchParams,
  ]);
  const fullName = `${owner}/${repo}`.toLowerCase();
  if (!isValidRepo(fullName)) notFound();
  const access = await workspaceAccess(slug);
  if (access.kind === "none") notFound();
  if (access.kind === "switch")
    return (
      <ActivateWorkspace
        orgId={access.workspace.orgId}
        name={access.workspace.name}
      />
    );
  const { workspace, orgId } = access;

  const record = await findOrgRepo(orgId, fullName);
  if (!record) notFound();

  const connectPlan = repoConnectPlan({
    gateway: gatewayUrl(),
    workspaceSlug: workspace.slug,
    repo: record,
    appOrigin: appUrl(),
  });
  let explorer: React.ReactNode;
  let offerSetup = false;
  if (!record.enabled) {
    explorer = (
      <p className="text-sm text-muted-foreground">
        This repository isn&apos;t served by GitFacet. An admin can enable it
        from the dashboard.
      </p>
    );
  } else {
    const [o, n] = record.githubRepo.split("/");
    const admin = (await currentSession())?.orgRole === "org:admin";
    let src: RepoSource | null = null;
    try {
      src = {
        apiUrl: githubApiUrl(),
        owner: o,
        name: n,
        branch: record.defaultBranch,
        token: await readTokenForRepo(record),
      };
      const [data, identity] = await Promise.all([
        loadRepo(src),
        currentIdentity(),
      ]);
      const me = identity
        ? directoryName(data.model.org, identity.sub, identity.emails, identity.iss)
        : null;
      offerSetup = !me && admin;
      explorer = (
        <Explorer
          model={data.model}
          sha={data.sha}
          repo={{
            owner: o,
            name: n,
            url: `${githubWebUrl()}/${record.githubRepo}`,
            readerBase: readerPath(workspace.slug, record.githubRepo),
            permissionsUrl: `/api/org/repos/${record.id}/permissions`,
          }}
          initialPath={sp.path ?? ""}
          initialAs={sp.as ?? ""}
          initialView={sp.view ?? ""}
          currentUser={me ?? ""}
        />
      );
    } catch (err) {
      if (src && (await isEmptyRepo(src))) {
        offerSetup = admin;
        explorer = (
          <p className="mx-auto max-w-4xl px-4 text-sm text-muted-foreground sm:px-6">
            This repository is empty: nobody is set up in it yet.
          </p>
        );
      } else {
        console.error("explorer:", (err as Error).message);
        explorer = (
          <p className="text-sm text-muted-foreground">
            This repository&apos;s permissions couldn&apos;t be read from
            GitHub. Try again in a moment.
          </p>
        );
      }
    }
  }

  return (
    <div className="w-full">
      <div className="mx-auto w-full max-w-4xl space-y-6 px-4 pt-6 sm:px-6">
        <Link
          href={workspacePath(workspace.slug)}
          className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground"
        >
          <ArrowLeft className="size-4" />
          {workspace.name}
        </Link>
        <div className="space-y-1">
          <h1 className="break-all font-mono text-xl font-semibold tracking-tight sm:text-2xl">
            {replicaName(workspace.slug, record.githubRepo)}
          </h1>
          <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              {record.private ? (
                <Lock className="size-3.5" />
              ) : (
                <Globe className="size-3.5" />
              )}
              {record.private ? "Private" : "Public"}
            </span>
            <span className="inline-flex items-center gap-1">
              <GitBranch className="size-3.5" />
              Served branch: {record.defaultBranch}
            </span>
            <a
              href={`${githubWebUrl()}/${record.githubRepo}`}
              className="hover:text-foreground hover:underline"
              rel="noopener"
            >
              Replica of {record.githubRepo} on GitHub
            </a>
          </p>
        </div>
        {offerSetup && (
          <div className="rounded-lg border bg-muted/30 px-4 py-3 text-sm">
            <AddYourself
              repoId={record.id}
              repoName={record.githubRepo}
              from={replicaPath(workspace.slug, record.githubRepo)}
              resume={sp.setup === record.id}
              error={flashFrom({ github_error: sp.github_error })?.text ?? null}
            >
              <p>
                <span className="font-medium">
                  You don&apos;t have access to this repository yet.
                </span>{" "}
                <span className="text-muted-foreground">
                  If you can write to it on GitHub, you can add yourself.
                </span>
              </p>
            </AddYourself>
          </div>
        )}
        {record.enabled && (
          <Card id="connect">
            <CardHeader>
              <CardTitle>Connect with Git</CardTitle>
              <CardDescription>
                Install the <code className="font-mono">gfct</code> CLI once, sign in to connect Git, and clone your filtered view — manually
                or with an AI agent.
              </CardDescription>
            </CardHeader>
            <CardContent>
              <ConnectRepo plan={connectPlan} />
            </CardContent>
          </Card>
        )}
      </div>
      <div className="mt-6">{explorer}</div>
    </div>
  );
}
