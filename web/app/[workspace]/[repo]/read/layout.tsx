import Link from "next/link";
import { notFound } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { directoryFile } from "@/lib/reader";
import { ReaderSidebar } from "@/components/reader/reader-sidebar";
import { ViewAsBar } from "@/components/reader/view-as";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { managedReaderContext, myReadableRepos, readerView } from "@/lib/server/reader";
import { currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { managedReaderPath, managedRepoName, managedRepoPath, repoPublicId, repoReaderPath, RESERVED_WORKSPACE_SECTIONS, workspaceIntegrationsPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

export default async function ManagedReaderLayout({
  params,
  children,
}: {
  params: Promise<{ workspace: string; repo: string }>;
  children: React.ReactNode;
}) {
  const { workspace: slug, repo: repoSlug } = await params;
  if (RESERVED_WORKSPACE_SECTIONS.has(repoSlug.toLowerCase())) notFound();

  const ctx = await managedReaderContext(slug, repoSlug);
  if (ctx.kind === "none") notFound();
  if (ctx.kind === "switch") {
    return <ActivateWorkspace orgId={ctx.orgId} name={ctx.name} />;
  }
  if (ctx.kind === "empty") {
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-3 p-8">
        <Link href={managedRepoPath(ctx.workspace.slug, ctx.record.repoSlug ?? repoSlug)} className="inline-flex items-center gap-1 text-sm text-muted-foreground">
          <ArrowLeft className="size-4" />
          {managedRepoName(ctx.workspace.slug, ctx.record.repoSlug ?? repoSlug)}
        </Link>
        <h1 className="text-xl font-semibold">This repository is empty.</h1>
      </main>
    );
  }
  if (ctx.kind !== "ok") {
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-3 p-8">
        <Link
          href={managedReaderPath(ctx.workspace.slug, ctx.record.repoSlug ?? repoSlug)}
          className="inline-flex items-center gap-1 text-sm text-muted-foreground"
        >
          <ArrowLeft className="size-4" />
          {managedRepoName(ctx.workspace.slug, ctx.record.repoSlug ?? repoSlug)}
        </Link>
        <h1 className="text-xl font-semibold">{ctx.kind === "disabled" ? "Not served by GitFacet" : "Temporarily unavailable"}</h1>
        <p className="text-muted-foreground">
          {ctx.kind === "disabled"
            ? "An admin can enable this repository from the dashboard."
            : "This repository couldn't be read right now. Try again in a moment."}
        </p>
      </main>
    );
  }

  const row = await store.getWorkspaceBySlug(ctx.workspace.slug);
  const readable = row ? await myReadableRepos(row) : [];
  const repos = readable.map((repo) => ({
    name: repoPublicId(ctx.workspace.slug, repo),
    href: repoReaderPath(ctx.workspace.slug, repo),
  }));
  const { ctx: shown, viewAs } = await readerView(ctx, async () => ctx);
  const admin = (await currentSession())?.orgRole === "org:admin";

  const directory = directoryFile(shown.tree);

  return (
    <div className="fixed inset-x-0 top-[75px] bottom-0 sm:top-[49px] flex flex-col overflow-hidden">
      {viewAs?.current && <ViewAsBar repoId={viewAs.repoId} name={viewAs.current} />}
      <div className="flex min-h-0 flex-1">
        <ReaderSidebar
          tree={shown.tree}
          base={managedReaderPath(ctx.workspace.slug, ctx.record.repoSlug ?? repoSlug)}
          title={ctx.record.repoSlug ?? repoSlug}
          workspace={ctx.workspace.name}
          workspaceHref={admin ? `/${encodeURIComponent(ctx.workspace.slug)}` : null}
          repos={repos.length > 1 ? repos : []}
          current={repoPublicId(ctx.workspace.slug, ctx.record)}
          peopleHref={directory && repoReaderPath(ctx.workspace.slug, ctx.record, directory)}
          connectHref={`${workspaceIntegrationsPath(ctx.workspace.slug, "git")}?repo=${encodeURIComponent(ctx.record.id)}`}
          integrationsHref={workspaceIntegrationsPath(ctx.workspace.slug)}
          me={ctx.me}
          viewAs={viewAs}
          defaultBranch={ctx.record.defaultBranch}
        />
        <div className="h-full min-w-0 flex-1">{children}</div>
      </div>
    </div>
  );
}
