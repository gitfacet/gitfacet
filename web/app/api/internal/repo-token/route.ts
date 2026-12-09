// POST /api/internal/repo-token — usage interne (passerelle Rust) uniquement.
// Authentification : `Authorization: Bearer $INTERNAL_API_SECRET`.
// Corps : { "user_id": "user_...", "repo": "owner/name" }
// 200 { workspace_id, workspace_slug, repo, token } · 400 · 401 · 403 · 503
import { timingSafeEqual } from "node:crypto";
import { resolveRepoToken } from "@/lib/repo-token";
import { findWorkspaceByRepo } from "@/lib/server/db";
import { isOrgMember } from "@/lib/server/clerk";
import { getRepoToken } from "@/lib/server/github-token";

const NO_STORE = { "Cache-Control": "no-store" };

function authorized(req: Request): boolean {
  const secret = process.env.INTERNAL_API_SECRET;
  if (!secret) return false;
  const got = Buffer.from(req.headers.get("authorization") ?? "");
  const want = Buffer.from(`Bearer ${secret}`);
  return got.length === want.length && timingSafeEqual(got, want);
}

export async function POST(req: Request) {
  if (!authorized(req)) {
    return Response.json({ error: "unauthorized" }, { status: 401, headers: NO_STORE });
  }
  let body: { user_id?: unknown; repo?: unknown };
  try {
    body = await req.json();
  } catch {
    return Response.json({ error: "invalid_request", detail: "body must be JSON" }, { status: 400, headers: NO_STORE });
  }
  try {
    const res = await resolveRepoToken(body, { findWorkspaceByRepo, isOrgMember, getRepoToken });
    return Response.json(res.body, { status: res.status, headers: NO_STORE });
  } catch (err) {
    console.error("repo-token: upstream failure", err);
    return Response.json({ error: "unavailable" }, { status: 503, headers: NO_STORE });
  }
}
