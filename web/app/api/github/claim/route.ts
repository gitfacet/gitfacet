// POST /api/github/claim — attaches an installation chosen from the signed gf_claim cookie list (§4.3.5).
import { CLAIM_COOKIE, NEXT_COOKIE, claimCandidates, handleClaim, parseNext, retarget } from "@/lib/github-install";
import { checkOrigin } from "@/lib/org";
import { currentSession } from "@/lib/server/session";
import { installDeps } from "@/lib/server/install-deps";
import { jsonNoStore, readCookie } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  if (!checkOrigin(req.headers.get("origin"), process.env.APP_URL)) return jsonNoStore({ error: "bad_origin" }, 403);
  let deps;
  try {
    deps = installDeps(req);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
  const body = await req.json().catch(() => null);
  const out = await handleClaim(body, await currentSession(), readCookie(req, CLAIM_COOKIE), deps);
  const next = parseNext(readCookie(req, NEXT_COOKIE));
  const done = typeof out.body.redirect === "string";
  const res = jsonNoStore(done ? { ...out.body, redirect: retarget(out.body.redirect as string, next) } : out.body, out.status);
  const cookies = done ? [...out.cookies, { name: NEXT_COOKIE, value: "", maxAge: 0, path: "/api/github" }] : out.cookies;
  for (const c of cookies) {
    res.cookies.set({ name: c.name, value: c.value, maxAge: c.maxAge, path: c.path, httpOnly: true, secure: true, sameSite: "lax" });
  }
  return res;
}

// GET /api/github/claim — GitHub accounts offered to choose from (no GitHub token, only names).
export async function GET(req: Request) {
  let deps;
  try {
    deps = installDeps(req);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
  const list = claimCandidates(await currentSession(), readCookie(req, CLAIM_COOKIE), deps);
  if (!list) return jsonNoStore({ error: "expired" }, 403);
  return jsonNoStore({ accounts: list });
}
