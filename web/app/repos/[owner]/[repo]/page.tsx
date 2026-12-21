import { notFound, redirect } from "next/navigation";
import { requireSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { keepQuery, replicaPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** Former URL of a repository page: redirects to /<workspace>/gh/<owner>/<repo> of the active workspace. */
export default async function LegacyRepoPage({
  params,
  searchParams,
}: {
  params: Promise<{ owner: string; repo: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const [{ owner, repo }, sp] = await Promise.all([params, searchParams]);
  const { orgId } = await requireSession();
  const ws = orgId ? await store.getWorkspaceByOrg(orgId) : null;
  if (!ws) notFound();
  redirect(`${replicaPath(ws.slug, `${owner}/${repo}`.toLowerCase())}${keepQuery(sp, ["path", "as", "view", "branch"])}`);
}
