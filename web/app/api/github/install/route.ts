// GET /api/github/install — administrateur de l'organisation active : démarre l'installation de la GitHub App.
import { startInstall } from "@/lib/github-install";
import { currentSession } from "@/lib/server/clerk";
import { installDeps } from "@/lib/server/install-deps";
import { jsonNoStore, redirectWithCookies } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function GET(req: Request) {
  let deps;
  try {
    deps = installDeps();
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
  const out = startInstall(await currentSession(), deps);
  if ("status" in out) return jsonNoStore({ error: "forbidden" }, 403);
  return redirectWithCookies(req, out.redirect, out.cookies);
}
