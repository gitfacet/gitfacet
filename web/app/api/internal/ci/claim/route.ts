import { consumeCiRun } from "@/lib/server/ci-lifecycle";
import { syncCiCheckRun } from "@/lib/server/ci-check-runs";
import { z } from "zod";
import { claimFailure } from "@/lib/ci-claim-main";
import { claimCiJob } from "@/lib/ci-claim-service";
import { loadMain } from "@/lib/server/ci-claim-main";
import { dbRun } from "@/lib/server/ci-db";
import { query, withTransaction } from "@/lib/server/db";
import { machineClient } from "@/lib/server/session";
import { mintIdToken } from "@/lib/server/ci-job-oidc";

const input = z.strictObject({ job_id: z.string().regex(/^[0-9A-HJKMNP-TV-Z]{26}$/), oidc_token: z.union([z.string().min(1), z.strictObject({ value: z.string().min(1) })]) });
const headers = { "Cache-Control": "no-store" };

export async function POST(req: Request) {
  const parsed = input.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return Response.json({ error: "claim_refused" }, { status: 403, headers });
  try {
    const result = await claimCiJob({
      loadRun: async (jobId) => { const r = await query("SELECT * FROM ci_runs WHERE job_id=$1", [jobId]); return r.rows[0] ? dbRun(r.rows[0] as Record<string, unknown>) : null; },
      loadMain,
      closeRefused: (run) => withTransaction(async (tx) => {
        const refused = await tx.query("UPDATE ci_runs SET status='refused', conclusion='refused', reason='claim_refused', ci_minutes_reserved=0, finished_at=now() WHERE job_id=$1 AND status='queued'", [run.job_id]);
        if (refused.rowCount) await syncCiCheckRun(tx, { ...run, status: "refused" });
      }),
      consume: (...args) => withTransaction(tx => consumeCiRun(tx, ...args)),
      mintIdToken,
      mintJwt: async (machineId, seconds, claims) => machineClient().mintJwt(machineId, seconds, undefined, claims),
    }, parsed.data);
    return Response.json(result, { headers });
  } catch (e) {
    const { status, body } = claimFailure(e);
    return Response.json(body, { status, headers });
  }
}
