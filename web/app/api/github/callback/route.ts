// GET /api/github/callback — GitHub redirect after installation (§4.3.4), and after a person proves
// their own access to a repository (lib/github-access.ts): the GitHub App has a single callback.
import { ACCESS_COOKIE, handleAccessCallback, isAccessState } from "@/lib/github-access";
import { handleCallback, INSTALL_COOKIE, NEXT_COOKIE, parseNext, retarget } from "@/lib/github-install";
import { currentSession } from "@/lib/server/session";
import { accessDeps, installDeps } from "@/lib/server/install-deps";
import { readCookie, redirectWithCookies } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function GET(req: Request) {
  const url = new URL(req.url);
  const state = url.searchParams.get("state");
  if (isAccessState(state)) {
    let access;
    try {
      access = accessDeps(req);
    } catch {
      return redirectWithCookies(req, "/onboarding?step=repos&github_error=not_configured", []);
    }
    const out = await handleAccessCallback({ code: url.searchParams.get("code"), state }, await currentSession(), readCookie(req, ACCESS_COOKIE), access);
    return redirectWithCookies(req, out.redirect, out.cookies);
  }
  const next = parseNext(readCookie(req, NEXT_COOKIE));
  let deps;
  try {
    deps = installDeps(req);
  } catch {
    return redirectWithCookies(req, retarget("/?github_error=github_unavailable", next), []);
  }
  const out = await handleCallback(
    {
      code: url.searchParams.get("code"),
      state,
      installation_id: url.searchParams.get("installation_id"),
      setup_action: url.searchParams.get("setup_action"),
    },
    await currentSession(),
    { install: readCookie(req, INSTALL_COOKIE) },
    deps,
  );
  // The return choice survives /connect/choose and another trip to GitHub, which still need it.
  const cookies = out.redirect === "/connect/choose" || /^https?:/.test(out.redirect) ? out.cookies : [...out.cookies, { name: NEXT_COOKIE, value: "", maxAge: 0, path: "/api/github" }];
  return redirectWithCookies(req, retarget(out.redirect, next), cookies);
}
