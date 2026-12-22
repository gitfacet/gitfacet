import { ciRunnerBindings } from "@/lib/server/ci-runner-bindings";
import { ciRunnerSettings, verifyCiInstallation } from "@/lib/ci-runner-settings";
import { ciRunnerConfig, readCiInstallation } from "@/lib/server/ci-runners";
import { auditRequest } from "@/lib/server/audit-request";
import { query } from "@/lib/server/db";
import { githubApiUrl, githubWebUrl } from "@/lib/server/env";
import { jsonNoStore } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

async function handle(req: Request) {
  try {
    const config = ciRunnerConfig();
    const session = await currentSession();
    const result = await ciRunnerSettings(req, {
      session,
      appUrl: process.env.APP_URL,
      read: readCiInstallation,
      ...ciRunnerBindings({ query }),
      mock: config.mode === "mock",
      verify: (value, accountId) => verifyCiInstallation(value, config, { apiUrl: githubApiUrl(), webUrl: githubWebUrl(), fetch }, accountId),
    });
    if (req.method !== "GET" && result.status === 200) {
      const { runner } = result.body as { runner: { org: string } | null };
      await auditRequest(req, session, { action: runner ? "ci_runner.connected" : "ci_runner.removed", resourceType: "ci_runner", resourceId: runner?.org });
    }
    return jsonNoStore(result.body, result.status);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as PUT, handle as DELETE };
