import { notFound, redirect } from "next/navigation";
import { DashboardView, flashFrom } from "@/components/dashboard/dashboard-view";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { loadOrgView, type OrgView } from "@/lib/org";
import { workspaceAccess } from "@/lib/server/workspace";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

type Search = { connected?: string; github?: string; github_error?: string };

/** /<workspace>: the workspace dashboard (its GitHub accounts and replicated repositories). */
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
  if (access.kind === "switch") return <ActivateWorkspace orgId={access.workspace.clerkOrgId} name={access.workspace.name} />;

  const { workspace, orgId, orgRole } = access;
  let view: OrgView;
  try {
    view = await loadOrgView(orgId, store);
  } catch (err) {
    console.error("dashboard:", (err as Error).message);
    return (
      <main className="mx-auto mt-[15vh] max-w-xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">Temporarily unavailable</h1>
        <p className="text-muted-foreground">The workspace&apos;s repositories couldn&apos;t be loaded. Try again in a moment.</p>
      </main>
    );
  }
  // An admin with nothing connected yet resumes onboarding.
  if (orgRole === "org:admin" && view.installations.length === 0) redirect("/onboarding");
  return <DashboardView orgName={workspace.name} view={view} admin={orgRole === "org:admin"} flash={flashFrom(sp)} />;
}
