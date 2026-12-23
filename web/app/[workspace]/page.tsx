import { notFound, redirect } from "next/navigation";
import { DashboardView } from "@/components/dashboard/dashboard-view";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { MemberWaitingState } from "@/components/workspace/member-waiting-state";
import { loadOrgView, type OrgView } from "@/lib/org";
import { classifyMemberWorkspaceState } from "@/lib/member-home";
import { workspaceAccess } from "@/lib/server/workspace";
import { store } from "@/lib/server/store";
import type { RepoRecord } from "@/lib/store";
import { myReadableRepos } from "@/lib/server/reader";
import { keepQuery, repoReaderPath, workspaceSettingsPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Search = { connected?: string; github?: string; github_error?: string };

/**
 * /<workspace>. An admin gets the workspace dashboard (the repositories it serves); a member goes straight to the reader of the first repository they can read.
 */
export default async function WorkspacePage({
  params,
  searchParams,
}: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<Search>;
}) {
  const [{ workspace: slug }, sp] = await Promise.all([params, searchParams]);
  const access = await workspaceAccess(slug);
  if (access.kind === "none") notFound();
  if (access.kind === "switch") return <ActivateWorkspace orgId={access.workspace.orgId} name={access.workspace.name} />;

  const { workspace, userId, orgId, orgRole } = access;
  if (orgRole !== "org:admin") {
    const [repos, readable] = await Promise.all([
      store.listWorkspaceRepos(workspace.id),
      myReadableRepos(workspace),
    ]);
    const state = classifyMemberWorkspaceState(repos, readable);
    if (state.kind === "redirect") redirect(repoReaderPath(workspace.slug, state.repo));
    if (state.kind === "setup_pending") return <MemberWaitingState workspaceName={workspace.name} />;
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">Nothing to read yet</h1>
        <p className="text-muted-foreground">
          You don&apos;t have rights in {workspace.name}&apos;s repository yet. Ask a workspace admin to give you access.
        </p>
      </main>
    );
  }
  let view: OrgView;
  let repos: RepoRecord[];
  try {
    [view, repos] = await Promise.all([loadOrgView(orgId, store), store.listWorkspaceRepos(workspace.id)]);
  } catch (err) {
    console.error("dashboard:", (err as Error).message);
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">Temporarily unavailable</h1>
        <p className="text-muted-foreground">The workspace&apos;s repository couldn&apos;t be loaded. Try again in a moment.</p>
      </main>
    );
  }
  // An admin with nothing connected yet resumes onboarding.
  if (view.managedRepos.length === 0 && view.installations.length === 0) redirect("/onboarding");
  // Back from GitHub: the outcome shows where the account's repositories are chosen.
  const notice = keepQuery(sp, ["connected", "github", "github_error"]);
  if (notice) redirect(`${workspaceSettingsPath(workspace.slug, "repositories")}${notice}`);
  return <DashboardView workspace={workspace} userId={userId} repos={repos} installations={view.installations} />;
}
