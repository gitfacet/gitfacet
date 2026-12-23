import Link from "next/link";
import { notFound, redirect } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { directoryFile } from "@/lib/reader";
import { ReaderSidebar } from "@/components/reader/reader-sidebar";
import { ViewAsBar } from "@/components/reader/view-as";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { myReadableRepos, readerContext, readerView } from "@/lib/server/reader";
import { currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { readerPath, replicaPath, repoPublicId, repoReaderPath, workspaceIntegrationsPath, workspacePath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /<workspace>/gh/<owner>/<repo>/read/…: the replica as read-only pages, filtered by the reader's rights. */
export default async function ReaderLayout({
  params,
  children,
}: {
  params: Promise<{ workspace: string; owner: string; repo: string }>;
  children: React.ReactNode;
}) {
  const { workspace: slug, owner, repo } = await params;
  const ctx = await readerContext(slug, owner, repo);
  if (ctx.kind === "none") notFound();
  if (ctx.kind === "switch") return <ActivateWorkspace orgId={ctx.orgId} name={ctx.name} />;
  // Nothing to read in an empty repository: the permissions page says so, and lets an admin set it up.
  if (ctx.kind === "empty") redirect(replicaPath(ctx.workspace.slug, ctx.record.githubRepo));
  if (ctx.kind !== "ok") {
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-3 p-8">
        <Link href={replicaPath(ctx.workspace.slug, ctx.record.githubRepo)} className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
          <ArrowLeft className="size-4" />
          {ctx.record.githubRepo}
        </Link>
        <h1 className="text-xl font-semibold">{ctx.kind === "disabled" ? "Not served by GitFacet" : "Temporarily unavailable"}</h1>
        <p className="text-muted-foreground">
          {ctx.kind === "disabled"
            ? "An admin can enable this repository from the dashboard."
            : "This repository couldn't be read from GitHub. Try again in a moment."}
        </p>
      </main>
    );
  }

  // The repositories to switch between: only those the person can read, and only when there are several.
  const [row, session] = await Promise.all([store.getWorkspaceBySlug(ctx.workspace.slug), currentSession()]);
  const readable = row ? await myReadableRepos(row) : [];
  const repos = readable.map((r) => ({ name: repoPublicId(ctx.workspace.slug, r), href: repoReaderPath(ctx.workspace.slug, r) }));
  const { ctx: shown, viewAs } = await readerView(ctx, async () => ctx);
  const admin = session?.orgRole === "org:admin";

  const directory = directoryFile(shown.tree);

  return (
    // App shell under the 49px app header, pinned to the bottom of the window (not a 100dvh
    // calculation, which can stop short of it): the sidebar and the page scroll on their own.
    <div className="fixed inset-x-0 top-[75px] bottom-0 sm:top-[49px] flex flex-col overflow-hidden">
      {viewAs?.current && <ViewAsBar repoId={viewAs.repoId} name={viewAs.current} />}
      <div className="flex min-h-0 flex-1">
        <ReaderSidebar
          tree={shown.tree}
          base={readerPath(ctx.workspace.slug, ctx.record.githubRepo)}
          title={ctx.record.githubRepo.split("/")[1]}
          workspace={ctx.workspace.name}
          workspaceHref={admin ? workspacePath(ctx.workspace.slug) : null}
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
