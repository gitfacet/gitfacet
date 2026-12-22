import { startCiInstall } from "@/lib/ci-runner-install";
import { ciInstallDeps } from "@/lib/server/ci-runner-install";
import { jsonNoStore, redirectWithCookies } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";

export async function GET(req: Request) {
  try {
    const out = startCiInstall(await currentSession(), ciInstallDeps());
    if (!out) return jsonNoStore({ error: "forbidden" }, 403);
    return redirectWithCookies(req, out.redirect, out.cookies);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
