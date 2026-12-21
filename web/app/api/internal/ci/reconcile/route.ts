import { checkInternalSecret, checkRequestSignature, claimInternalNonce, readLimited } from "@/lib/internal-api";
import { getPool } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { reconcileRepositoryCiSecrets } from "@/lib/server/ci-reconcile";

export async function POST(req: Request) {
  const current = process.env.INTERNAL_API_SECRET;
  const previous = process.env.INTERNAL_API_SECRET_PREVIOUS;
  if (!checkInternalSecret(req.headers.get("authorization"), { current, previous })) return Response.json({ error: "unauthorized" }, { status: 401 });
  const raw = await readLimited(req, 16 * 1024);
  if (!raw || !checkRequestSignature(req, raw, { current, previous })) return Response.json({ error: "unauthorized" }, { status: 401 });
  if (!(await claimInternalNonce(getPool(), requireEnv("BETTER_AUTH_SECRET"), req))) return Response.json({ error: "unauthorized" }, { status: 401 });
  const body = JSON.parse(new TextDecoder().decode(raw)) as { workspace?: unknown; repoId?: unknown; gracePeriodMs?: unknown; maxWork?: unknown };
  if (typeof body.workspace !== "string" || typeof body.repoId !== "string") return Response.json({ error: "invalid_request" }, { status: 400 });
  const result = await reconcileRepositoryCiSecrets(body.workspace, body.repoId, {
    ...(typeof body.gracePeriodMs === "number" ? { gracePeriodMs: body.gracePeriodMs } : {}),
    ...(typeof body.maxWork === "number" ? { maxWork: body.maxWork } : {}),
  });
  return Response.json(result, { headers: { "Cache-Control": "no-store" } });
}
