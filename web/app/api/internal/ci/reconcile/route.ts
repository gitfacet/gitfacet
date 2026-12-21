import { checkInternalSecret, checkRequestSignature, claimInternalNonce, parseSigningRequired, readLimited } from "@/lib/internal-api";
import { getPool } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { reconcileRepositoryCiSecrets } from "@/lib/server/ci-reconcile";

export async function POST(req: Request) {
  const current = process.env.INTERNAL_API_SECRET;
  const previous = process.env.INTERNAL_API_SECRET_PREVIOUS;
  const env = { current, previous, signingRequired: parseSigningRequired(process.env.INTERNAL_API_SIGNING_REQUIRED) };
  if (!checkInternalSecret(req.headers.get("authorization"), env)) return Response.json({ error: "unauthorized" }, { status: 401 });
  if ((req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return Response.json({ error: "invalid_request" }, { status: 400 });
  const raw = await readLimited(req, 16 * 1024);
  const signed = ["x-gitfacet-timestamp", "x-gitfacet-nonce", "x-gitfacet-signature"].some((name) => req.headers.has(name));
  if (!raw || (env.signingRequired || signed) && !checkRequestSignature(req, raw, env)) return Response.json({ error: "unauthorized" }, { status: 401 });
  if ((env.signingRequired || signed) && !(await claimInternalNonce(getPool(), requireEnv("BETTER_AUTH_SECRET"), req))) return Response.json({ error: "unauthorized" }, { status: 401 });
  let body: { workspace?: unknown; repoId?: unknown; gracePeriodMs?: unknown; maxWork?: unknown };
  try { body = JSON.parse(new TextDecoder().decode(raw)); } catch { return Response.json({ error: "invalid_request" }, { status: 400 }); }
  if (typeof body.workspace !== "string" || typeof body.repoId !== "string") return Response.json({ error: "invalid_request" }, { status: 400 });
  const result = await reconcileRepositoryCiSecrets(body.workspace, body.repoId, {
    ...(typeof body.gracePeriodMs === "number" ? { gracePeriodMs: body.gracePeriodMs } : {}),
    ...(typeof body.maxWork === "number" ? { maxWork: body.maxWork } : {}),
  });
  return Response.json(result, { headers: { "Cache-Control": "no-store" } });
}
