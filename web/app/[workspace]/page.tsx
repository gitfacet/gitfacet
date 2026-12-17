import { notFound, redirect } from "next/navigation";
import { DashboardView, flashFrom } from "@/components/dashboard/dashboard-view";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { MemberWaitingState } from "@/components/workspace/member-waiting-state";
import { loadOrgView, type OrgView } from "@/lib/org";
import { classifyMemberWorkspaceState } from "@/lib/member-home";
import { workspaceAccess } from "@/lib/server/workspace";
import { store } from "@/lib/server/store";
import { myReadableRepos } from "@/lib/server/reader";
import { repoReaderPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Search = { connected?: string; github?: string; github_error?: string };

/**
 * /<workspace>. An admin gets the workspace dashboard (its GitHub accounts and replicated
 * repositories); a member goes straight to the reader of the first repository they can read.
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

  const { workspace, orgId, orgRole } = access;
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
  try {
    view = await loadOrgView(orgId, store);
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
  if (orgRole === "org:admin" && view.managedRepos.length === 0 && view.installations.length === 0) redirect("/onboarding");
  return <DashboardView orgName={workspace.name} view={view} admin={orgRole === "org:admin"} flash={flashFrom(sp)} />;
}
