// GET /api/github/callback — retour de GitHub après l'installation (§4.3.4).
import { handleCallback, INSTALL_COOKIE, NEXT_COOKIE, parseNext, retarget } from "@/lib/github-install";
import { currentSession } from "@/lib/server/clerk";
import { installDeps } from "@/lib/server/install-deps";
import { readCookie, redirectWithCookies } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function GET(req: Request) {
  const url = new URL(req.url);
  const next = parseNext(readCookie(req, NEXT_COOKIE));
  let deps;
  try {
    deps = installDeps();
  } catch {
    return redirectWithCookies(req, retarget("/?github_error=github_unavailable", next), []);
  }
  const out = await handleCallback(
    {
      code: url.searchParams.get("code"),
      state: url.searchParams.get("state"),
      installation_id: url.searchParams.get("installation_id"),
      setup_action: url.searchParams.get("setup_action"),
    },
    await currentSession(),
    { install: readCookie(req, INSTALL_COOKIE) },
    deps,
  );
  // The return choice survives until /connect/choose, which still needs it.
  const cookies = out.redirect === "/connect/choose" ? out.cookies : [...out.cookies, { name: NEXT_COOKIE, value: "", maxAge: 0, path: "/api/github" }];
  return redirectWithCookies(req, retarget(out.redirect, next), cookies);
}
