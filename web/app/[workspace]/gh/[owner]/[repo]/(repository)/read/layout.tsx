import Link from "next/link";
import { notFound, redirect } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { readerContext } from "@/lib/server/reader";
import { replicaPath } from "@/lib/workspace-paths";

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

  return children;
}
