// GET /api/github/access?repo=<id>[&from=<page>] — a workspace admin proves, with their own GitHub account, that
// they can write to a repository before adding themselves to it.
import { startAccessCheck } from "@/lib/github-access";
import { accessDeps } from "@/lib/server/install-deps";
import { jsonNoStore, redirectWithCookies } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

export async function GET(req: Request) {
  let deps;
  try {
    deps = accessDeps(req);
  } catch {
    return redirectWithCookies(req, "/onboarding?step=repos&github_error=not_configured", []);
  }
  const query = new URL(req.url).searchParams;
  const out = await startAccessCheck(await currentSession(), query.get("repo") ?? "", query.get("from"), deps);
  return out ? redirectWithCookies(req, out.redirect, out.cookies) : jsonNoStore({ error: "not_found" }, 404);
}
