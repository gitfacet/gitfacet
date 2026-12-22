import { verifiedCiCaller } from "@/lib/server/ci-caller";
import { issuerUrl } from "@/lib/server/auth";
import { z } from "zod";
import { checkInternalSecret, checkRequestSignature, claimInternalNonce, parseSigningRequired, readLimited } from "@/lib/internal-api";
import { MAX_RECONCILE_WORK } from "@/lib/ci-reconcile";
import { purgeCiLogs } from "@/lib/server/ci-lifecycle";
import { getPool, query } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { reconcileRepositoryCiSecrets } from "@/lib/server/ci-reconcile";

const reconcileSchema = z.strictObject({
  sub: z.string().min(1).optional(),
  workspace: z.string().min(1),
  repoId: z.string().min(1),
  gracePeriodMs: z.number().finite().min(0).optional(),
  maxWork: z.number().int().min(1).max(MAX_RECONCILE_WORK).optional(),
  maxDeletes: z.number().int().min(0).max(MAX_RECONCILE_WORK).optional(),
});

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
  let parsed;
  try { parsed = reconcileSchema.safeParse(JSON.parse(new TextDecoder().decode(raw))); } catch { return Response.json({ error: "invalid_request" }, { status: 400 }); }
  if (!parsed.success) return Response.json({ error: "invalid_request" }, { status: 400 });
  const { sub, workspace, repoId, gracePeriodMs, maxWork, maxDeletes } = parsed.data;
  const headers = { "Cache-Control": "no-store" };
  await purgeCiLogs(getPool());
  if (sub === undefined) {
    return Response.json({ swept: false, inspected: 0, recorded: 0, deleted: 0, cleared: 0 }, { headers });
  }
  const caller = await verifiedCiCaller(sub, issuerUrl(), query);
  const result = await reconcileRepositoryCiSecrets(workspace, repoId, caller, {
    ...(gracePeriodMs !== undefined ? { gracePeriodMs } : {}),
    ...(maxWork !== undefined ? { maxWork } : {}),
    ...(maxDeletes !== undefined ? { maxDeletes } : {}),
  });
  return Response.json({ ...result, swept: true }, { headers });
}
