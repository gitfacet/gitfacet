import { checkInternalSecret, checkRequestSignature, claimInternalNonce, readLimited } from "@/lib/internal-api";
import { pgPool, query } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
export async function POST(req: Request) {
  const raw = await readLimited(req, 256 * 1024); const internal = { current: process.env.INTERNAL_API_SECRET, previous: process.env.INTERNAL_API_SECRET_PREVIOUS };
  if (!raw || !checkInternalSecret(req.headers.get("authorization"), internal) || !checkRequestSignature(req, raw, internal) || !(await claimInternalNonce(pgPool, requireEnv("BETTER_AUTH_SECRET"), req))) return Response.json({ error: "unauthorized" }, { status: 401 });
  let body: unknown; try { body = JSON.parse(new TextDecoder().decode(raw)); } catch { return Response.json({ error: "invalid_request" }, { status: 400 }); }
  if (!body || typeof body !== "object" || typeof (body as any).repo_id !== "string" || !Array.isArray((body as any).commits)) return Response.json({ error: "invalid_request" }, { status: 400 });
  const b = body as any; for (const sha of b.commits) if (typeof sha !== "string" || !/^[0-9a-f]{40}$/.test(sha)) return Response.json({ error: "invalid_request" }, { status: 400 });
  for (const sha of b.commits) await query("INSERT INTO ci_branch_pushers(repo_id,commit_sha,pusher_identity,pusher_sub,pusher_iss) VALUES($1,$2,$3,$4,$5) ON CONFLICT (repo_id,commit_sha) DO NOTHING", [b.repo_id, sha, b.pusher_identity, b.pusher_sub ?? null, b.pusher_iss ?? null]);
  return Response.json({ ok: true });
}
