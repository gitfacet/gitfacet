import { checkInternalSecret, checkRequestSignature, claimInternalNonce, readLimited } from "@/lib/internal-api";
import { pgPool, query } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
export async function POST(req: Request) {
  const raw = await readLimited(req, 512 * 1024); const internal = { current: process.env.INTERNAL_API_SECRET, previous: process.env.INTERNAL_API_SECRET_PREVIOUS };
  if (!raw || !checkInternalSecret(req.headers.get("authorization"), internal) || !checkRequestSignature(req, raw, internal) || !(await claimInternalNonce(pgPool, requireEnv("BETTER_AUTH_SECRET"), req))) return Response.json({ error: "unauthorized" }, { status: 401 });
  let body: any; try { body = JSON.parse(new TextDecoder().decode(raw)); } catch { return Response.json({ error: "invalid_request" }, { status: 400 }); }
  if (!body || !["push:main", "push:branch"].includes(body.trigger_event) || typeof body.repo_id !== "string") return Response.json({ error: "invalid_request" }, { status: 400 });
  if (body.permissions_changed && body.trigger_event === "push:main") { /* reconciliation is intentionally bounded by its worker */ }
  return Response.json({ ok: true });
}
