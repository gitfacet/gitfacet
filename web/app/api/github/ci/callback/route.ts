import { CI_INSTALL_COOKIE, clearCiInstall, finishCiInstall } from "@/lib/ci-runner-install";
import { auditRequest } from "@/lib/server/audit-request";
import { ciInstallDeps } from "@/lib/server/ci-runner-install";
import { readCookie, redirectWithCookies } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { workspaceSettingsPath } from "@/lib/workspace-paths";

export async function GET(req: Request) {
  const cleared = [clearCiInstall()];
  const session = await currentSession();
  if (!session?.orgId || session.orgRole !== "org:admin") return redirectWithCookies(req, "/", cleared);
  const workspace = await store.getWorkspaceByOrg(session.orgId);
  if (!workspace) return redirectWithCookies(req, "/", cleared);
  const settings = workspaceSettingsPath(workspace.slug);
  const query = new URL(req.url).searchParams;
  try {
    const connected = await finishCiInstall({
      code: query.get("code"), state: query.get("state"),
      installation_id: query.get("installation_id"), setup_action: query.get("setup_action"),
    }, session, readCookie(req, CI_INSTALL_COOKIE), ciInstallDeps());
    if (connected) {
      await auditRequest(req, session, { action: "ci_runner.connected", resourceType: "ci_runner", metadata: { via: "github_app_install" } });
      return redirectWithCookies(req, settings, cleared);
    }
  } catch {
    // Keep OAuth errors and GitHub response details out of URLs and logs.
  }
  return redirectWithCookies(req, `${settings}?ci_error=connection_failed`, cleared);
}
