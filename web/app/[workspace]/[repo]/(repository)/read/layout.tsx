import Link from "next/link";
import { notFound } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { managedReaderContext } from "@/lib/server/reader";
import { managedReaderPath, managedRepoName, managedRepoPath, RESERVED_WORKSPACE_SECTIONS } from "@/lib/workspace-paths";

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

  return children;
}
