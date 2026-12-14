// GET /api/github/install — admin of the active organization: starts installing the GitHub App.
// `?next=onboarding`: GitHub's callback returns to onboarding instead of the dashboard.
import { parseNext, retarget, startInstall } from "@/lib/github-install";
import { currentSession } from "@/lib/server/session";
import { installDeps } from "@/lib/server/install-deps";
import { jsonNoStore, redirectWithCookies } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function GET(req: Request) {
  const next = parseNext(new URL(req.url).searchParams.get("next"));
  let deps;
  try {
    deps = installDeps(req);
  } catch {
    return redirectWithCookies(req, retarget("/?github_error=not_configured", next), []);
  }
  const out = startInstall(await currentSession(), deps, next);
  if ("status" in out) return jsonNoStore({ error: "forbidden" }, 403);
  return redirectWithCookies(req, out.redirect, out.cookies);
}
