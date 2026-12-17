import { cookies } from "next/headers";
import { redirect } from "next/navigation";
import { currentSession, getOrg, listUserOrgIds } from "@/lib/server/session";
import { DashboardView } from "@/components/dashboard/dashboard-view";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { LAST_WORKSPACE_COOKIE, pickWorkspaceOrg } from "@/lib/last-workspace";
import { store } from "@/lib/server/store";
import { keepQuery, workspacePath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Search = Record<string, string | string[] | undefined>;

/**
 * Entry point. Signed out: the public home page (/home). Signed in: the active workspace
 * (/<workspace>), keeping the GitHub-install notices. A fresh session (just signed in) has no
 * active workspace: it opens the one this device used last, else the user's first one; only a
 * user with no workspace at all goes to onboarding.
 */
export default async function Root({ searchParams }: { searchParams: Promise<Search> }) {
  const [session, params] = await Promise.all([currentSession(), searchParams]);
  if (!session) redirect("/home");
  const { orgId, orgRole } = session;
  if (!orgId) {
    const [orgIds, jar] = await Promise.all([listUserOrgIds(session.userId), cookies()]);
    const target = pickWorkspaceOrg(orgIds, jar.get(LAST_WORKSPACE_COOKIE)?.value);
    if (!target) redirect("/onboarding");
    // Activating sets the session's organization, then reloads this page, which goes on from there.
    const { name } = await getOrg(target);
    return <ActivateWorkspace orgId={target} name={name} />;
  }

  const ws = await store.getWorkspaceByOrg(orgId);
  if (ws) redirect(`${workspacePath(ws.slug)}${keepQuery(params, ["connected", "github", "github_error"])}`);

  // The workspace gets its slug (and URL) when its first GitHub account is connected.
  if (orgRole === "org:admin") redirect("/onboarding");
  const { name } = await getOrg(orgId);
  return <DashboardView orgName={name} view={{ workspace: null, installations: [], managedRepos: [] }} admin={false} flash={null} />;
}
