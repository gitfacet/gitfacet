import "server-only";
import { auth } from "@clerk/nextjs/server";
import { redirect } from "next/navigation";
import { workspaceSettingsPath } from "@/lib/workspace-paths";
import { store } from "./store";

/** Sends the user to the settings of the active workspace, or to onboarding if it has none yet. */
export async function redirectToActiveSettings(section?: "team"): Promise<never> {
  const { orgId } = await auth.protect();
  const ws = orgId ? await store.getWorkspaceByOrg(orgId) : null;
  redirect(ws ? workspaceSettingsPath(ws.slug, section) : "/onboarding");
}
