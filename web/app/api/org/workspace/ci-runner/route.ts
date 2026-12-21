import { ciRunnerSettings, verifyCiInstallation } from "@/lib/ci-runner-settings";
import { ciRunnerConfig, readCiInstallation } from "@/lib/server/ci-runners";
import { query } from "@/lib/server/db";
import { githubApiUrl, githubWebUrl } from "@/lib/server/env";
import { jsonNoStore } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

async function handle(req: Request) {
  try {
    const result = await ciRunnerSettings(req, {
      session: await currentSession(),
      appUrl: process.env.APP_URL,
      read: readCiInstallation,
      verify: (value) => verifyCiInstallation(value, ciRunnerConfig(), { apiUrl: githubApiUrl(), webUrl: githubWebUrl(), fetch }),
      async save(orgId, runner) {
        const result = await query(
          "UPDATE workspaces SET ci_runner_org=$2, ci_runner_installation_id=$3 WHERE org_id=$1",
          [orgId, runner?.org ?? null, runner?.installationId ?? null],
        );
        return result.rowCount === 1;
      },
    });
    return jsonNoStore(result.body, result.status);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as PUT, handle as DELETE };
