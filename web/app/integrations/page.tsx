import { redirect } from "next/navigation";
import { requireSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { workspaceIntegrationsPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /integrations: the active workspace's integrations page (the workspace menu links here). */
export default async function IntegrationsRedirect() {
  const { orgId } = await requireSession();
  const ws = orgId ? await store.getWorkspaceByOrg(orgId) : null;
  redirect(ws ? workspaceIntegrationsPath(ws.slug) : "/onboarding");
}
