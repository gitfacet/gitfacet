import { RepositoryShell } from "@/components/reader/repository-shell";
import { managedReaderContext } from "@/lib/server/reader";

export const dynamic = "force-dynamic";

/** /<workspace>/<repo>/*: every page of a managed repository keeps the repository's sidebar. */
export default async function RepositoryLayout({ params, children }: {
  params: Promise<{ workspace: string; repo: string }>;
  children: React.ReactNode;
}) {
  const p = await params;
  const ctx = await managedReaderContext(p.workspace, p.repo);
  // Empty, disabled, unavailable or not theirs: there is no tree to show, and each page says why.
  if (ctx.kind !== "ok") return children;
  return <RepositoryShell ctx={ctx}>{children}</RepositoryShell>;
}
