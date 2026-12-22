import { notFound } from "next/navigation";
import { currentIdentity } from "@/lib/server/session";
import { workspaceMembership } from "@/lib/server/workspace";
import { findOrgManagedRepo, findOrgRepo } from "@/lib/server/repo-access";
import { repoWebPath, repoPublicId } from "@/lib/workspace-paths";
import { pullsFor } from "@/lib/server/pulls";
import { PullError } from "@/lib/pull-store";
import { fetchFacetBranches } from "@/lib/gateway-facet";
import { PullBoard, type PullDetail, type PullList } from "./pull-board";

export type PullPageProps = {
  params: Promise<{ workspace: string; repo: string; owner?: string; parts?: string[] }>;
  searchParams: Promise<{
    q?: string;
    state?: string;
    before?: string;
    author?: string;
    reviewer?: string;
    draft?: string;
  }>;
};

export async function PullPage({ params, searchParams }: PullPageProps) {
  const { workspace: slug, repo, owner, parts = [] } = await params;
  if (parts.length > 1 || (parts.length && !/^[1-9]\d{0,9}$/.test(parts[0]))) notFound();
  const identity = await currentIdentity();
  if (!identity) notFound();
  const workspace = await workspaceMembership(identity.sub, slug);
  if (!workspace) notFound();
  const record = owner
    ? await findOrgRepo(workspace.orgId, `${owner}/${repo}`.toLowerCase())
    : await findOrgManagedRepo(workspace.orgId, repo);
  if (!record?.enabled || Boolean(owner) === (record.storageProvider === "managed_github")) notFound();
  const root = repoWebPath(workspace.slug, record);
  const number = parts.length ? Number(parts[0]) : undefined;
  const { q, state, before, author, reviewer, draft } = await searchParams;
  const filters = Object.fromEntries(Object.entries({ author, reviewer, draft }).filter(([, value]) => value));
  try {
    const call = await pullsFor(slug, record.id, identity.sub);
    const props = {
      name: repoPublicId(workspace.slug, record),
      root,
      api: `/api/v1/workspaces/${slug}/repos/${record.id}/pulls`,
      main: record.defaultBranch,
    };
    if (number) {
      const detail = (await call(number, { action: "view" })) as PullDetail;
      const diff = (await call(number, { action: "diff" })) as Pick<PullDetail, "revision" | "files">;
      if (detail.revision !== diff.revision) throw new PullError(409, "revision_conflict");
      return (
        <PullBoard
          {...props}
          detail={{ ...detail, files: diff.files }}
          canManage={detail.opener === identity.sub || detail.writable}
        />
      );
    }
    const list = (await call(undefined, {
      action: "list",
      q,
      state: state || undefined,
      before,
      ...filters,
    })) as PullList;
    const visible = await fetchFacetBranches({ repoPath: root.slice(1), caller: identity });
    return (
      <PullBoard
        {...props}
        list={list}
        branches={visible.branches.map((b) => b.name)}
        query={q}
        state={state}
        filters={filters as Record<string, string>}
      />
    );
  } catch (error) {
    if (error instanceof PullError && [400, 404].includes(error.status)) notFound();
    return (
      <main className="mx-auto max-w-3xl p-8">Pull requests are temporarily unavailable. Refresh to try again.</main>
    );
  }
}
