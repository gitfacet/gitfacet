import { runnerPoolSettings } from "@/lib/ci-runner-pool-settings";
import { poolSettingsDeps } from "@/lib/server/ci-runner-pool-deps";
import { jsonNoStore } from "@/lib/server/http";

export const dynamic = "force-dynamic";

async function handle(req: Request) {
  try {
    const result = await runnerPoolSettings(req, await poolSettingsDeps(req));
    return jsonNoStore(result.body, result.status);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as POST };
