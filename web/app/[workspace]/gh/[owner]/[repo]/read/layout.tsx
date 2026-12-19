import Link from "next/link";
import { notFound, redirect } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { ReaderSidebar } from "@/components/reader/reader-sidebar";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { isEmptyRecord, myReadableRepos, readerContext } from "@/lib/server/reader";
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
  if (ctx.kind === "empty") {
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-3 p-8">
        <Link href={replicaPath(ctx.workspace.slug, ctx.record.githubRepo)} className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
          <ArrowLeft className="size-4" />
          {ctx.record.githubRepo}
        </Link>
        <h1 className="text-xl font-semibold">This repository is empty.</h1>
      </main>
    );
  }
  // Nothing to read in an empty repository: the permissions page says so, and lets an admin set it up.
  if (ctx.kind === "error" && (await isEmptyRecord(ctx.record))) redirect(replicaPath(ctx.workspace.slug, ctx.record.githubRepo));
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
  const admin = session?.orgRole === "org:admin";

  return (
    // App shell under the 49px app header, pinned to the bottom of the window (not a 100dvh
    // calculation, which can stop short of it): the sidebar and the page scroll on their own.
    <div className="fixed inset-x-0 top-[49px] bottom-0 flex overflow-hidden">
      <ReaderSidebar
        tree={ctx.tree}
        base={readerPath(ctx.workspace.slug, ctx.record.githubRepo)}
        title={ctx.record.githubRepo.split("/")[1]}
        workspace={ctx.workspace.name}
        workspaceHref={admin ? workspacePath(ctx.workspace.slug) : null}
        repos={repos.length > 1 ? repos : []}
        current={repoPublicId(ctx.workspace.slug, ctx.record)}
        connectHref={`${replicaPath(ctx.workspace.slug, ctx.record.githubRepo)}#connect`}
        integrationsHref={workspaceIntegrationsPath(ctx.workspace.slug)}
        me={ctx.me}
      />
      <div className="h-full min-w-0 flex-1">{children}</div>
    </div>
  );
}
