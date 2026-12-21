import { z } from "zod";
import { claimCiJob, CiClaimRefused } from "@/lib/ci-claim-service";
import { query } from "@/lib/server/db";
const input = z.strictObject({ job_id: z.string().regex(/^[0-9A-HJKMNP-TV-Z]{26}$/), oidc_token: z.union([z.string().min(1), z.strictObject({ value: z.string().min(1) })]) });
export async function POST(req: Request) {
  const headers = { "Cache-Control": "no-store" }; let body: unknown; try { body = await req.json(); } catch { return Response.json({ error: "claim_refused" }, { status: 403, headers }); }
  const parsed = input.safeParse(body); if (!parsed.success) return Response.json({ error: "claim_refused" }, { status: 403, headers });
  try { const result = await claimCiJob({ loadRun: async (jobId) => { const r = await query("SELECT * FROM ci_runs WHERE job_id=$1", [jobId]); return r.rows[0] as any ?? null; }, loadMain: async () => { throw new Error("main model unavailable"); }, closeRefused: async () => undefined, consume: async () => false, mintJwt: async () => ({ token: "" }) }, parsed.data); return Response.json(result, { headers }); } catch (e) { if (e instanceof CiClaimRefused) return Response.json({ error: "claim_refused" }, { status: 403, headers }); throw e; }
}
