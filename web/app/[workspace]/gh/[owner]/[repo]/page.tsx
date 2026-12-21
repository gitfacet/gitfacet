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
import { isValidRepo } from "@/lib/repo-token";
import { appUrl } from "@/lib/server/auth";
import { gatewayUrl, githubWebUrl } from "@/lib/server/env";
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
import { currentIdentity, currentSession } from "@/lib/server/session";
import { readerContextCore } from "@/lib/server/reader";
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
    branch?: string;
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
    const admin = (await currentSession())?.orgRole === "org:admin";
    try {
      const identity = await currentIdentity();
      const ctx = identity ? await readerContextCore(identity, workspace.slug, fullName, { workspace, record }, sp.branch, { includeBranches: true }) : { kind: "none" as const };
      if (sp.branch && sp.branch !== record.defaultBranch && ctx.kind === "none") throw new Error("invalid branch");
      if (ctx.kind === "empty") {
        offerSetup = admin;
        explorer = <p className="text-sm text-muted-foreground">This repository is empty.</p>;
      } else if (ctx.kind !== "ok") {
        throw new Error("facet unavailable");
      } else {
        offerSetup = !ctx.me && admin;
        explorer = (
        <Explorer
          model={ctx.model}
          sha={ctx.sha}
          repo={{
            owner,
            name: repo,
            url: `${githubWebUrl()}/${record.githubRepo}`,
            readerBase: readerPath(workspace.slug, record.githubRepo),
            permissionsUrl: `/api/org/repos/${record.id}/permissions`,
            branch: ctx.branch,
            defaultBranch: record.defaultBranch,
            branches: ctx.branches ?? [{ name: record.defaultBranch, facet_commit: "" }],
          }}
          initialPath={sp.path ?? ""}
          initialAs={sp.as ?? ""}
          initialView={sp.view ?? ""}
          branch={ctx.branch}
          defaultBranch={record.defaultBranch}
          branches={ctx.branches ?? [{ name: record.defaultBranch, facet_commit: "" }]}
          currentUser={ctx.me ?? ""}
        />
        );
      }
    } catch (err) {
      if ((err as Error).message === "invalid branch") notFound();
      console.error("explorer:", (err as Error).message);
      explorer = <p className="text-sm text-muted-foreground">This repository&apos;s contents are temporarily unavailable. Try again in a moment.</p>;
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
        {record.enabled && <Link className="inline-flex items-center gap-1.5 text-sm font-medium hover:underline" href={`${replicaPath(workspace.slug, record.githubRepo)}/pulls`}>Pull requests</Link>}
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
