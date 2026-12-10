import { auth } from "@clerk/nextjs/server";
import { redirect } from "next/navigation";
import { DashboardView } from "@/components/dashboard/dashboard-view";
import { getOrg } from "@/lib/server/clerk";
import { store } from "@/lib/server/store";
import { keepQuery, workspacePath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Search = Record<string, string | string[] | undefined>;

/**
 * Entry point. Signed out: the public home page (/home). Signed in: the active workspace
 * (/<workspace>), keeping the GitHub-install notices; no workspace yet: onboarding.
 */
export default async function Root({ searchParams }: { searchParams: Promise<Search> }) {
  const [{ userId, orgId, orgRole }, params] = await Promise.all([auth(), searchParams]);
  if (!userId) redirect("/home");
  if (!orgId) redirect("/onboarding");

  const ws = await store.getWorkspaceByOrg(orgId);
  if (ws) redirect(`${workspacePath(ws.slug)}${keepQuery(params, ["connected", "github", "github_error"])}`);

  // The workspace gets its slug (and URL) when its first GitHub account is connected.
  if (orgRole === "org:admin") redirect("/onboarding");
  const { name } = await getOrg(orgId);
  return <DashboardView orgName={name} view={{ workspace: null, installations: [] }} admin={false} flash={null} />;
}
