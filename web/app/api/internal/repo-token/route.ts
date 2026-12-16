// POST /api/internal/repo-token — interface I4, called by the SaaS gateway only.
// Authentication: bearer secret plus HMAC-SHA256 request signature. Set INTERNAL_API_SIGNING_REQUIRED=0, false, or off during a zero-downtime migration.
// JSON body <= 4 KiB: { "user_id": "user_...", "workspace"?: "acme", "repo": "owner/name", "refresh": false }
// `workspace` comes from clone URLs `<workspace>/gh/<owner>/<repo>.git`; absent for the legacy `<owner>/<repo>.git`.
// 200 { workspace_id, workspace_slug, repo, branch, token, expires_at } · 400 · 401 · 403 · 503
import { handleRepoTokenRequest, parseSigningRequired } from "@/lib/internal-api";
import { repoTokenDeps } from "@/lib/server/wiring";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  return handleRepoTokenRequest(req, repoTokenDeps(), {
    current: process.env.INTERNAL_API_SECRET,
    previous: process.env.INTERNAL_API_SECRET_PREVIOUS,
    signingRequired: parseSigningRequired(process.env.INTERNAL_API_SIGNING_REQUIRED),
  });
}
