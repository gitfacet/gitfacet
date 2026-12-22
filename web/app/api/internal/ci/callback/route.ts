import { syncCiCheckRun } from "@/lib/server/ci-check-runs";
import { z } from "zod";
import { callbackCiJob, CiCallbackRefused } from "@/lib/ci-callback-service";
import { dbRun } from "@/lib/server/ci-db";
import { query, withTransaction } from "@/lib/server/db";
export async function POST(req: Request) {
  const parsed = z.strictObject({ conclusion: z.enum(["success", "failure", "cancelled", "timed_out"]) }).safeParse(await req.json().catch(() => null)); const headers = { "Cache-Control": "no-store" };
  if (!parsed.success) return Response.json({ error: "callback_refused" }, { status: 403, headers });
  try {
    return Response.json(await callbackCiJob({
      loadRunningByHash: async (hash) => { const r = await query("SELECT * FROM ci_runs WHERE callback_token_hash=$1 AND status='running'", [hash]); return r.rows[0] ? dbRun(r.rows[0] as Record<string, unknown>) : null; },
      complete: (run, conclusion, used, now) => withTransaction(async (tx) => {
        const result = await tx.query("UPDATE ci_runs SET status='completed', conclusion=$1, ci_minutes_used=$2, ci_minutes_reserved=0, callback_token_hash=NULL, finished_at=$3 WHERE job_id=$4 AND status='running'", [conclusion, used, now, run.job_id]);
        if (result.rowCount) await syncCiCheckRun(tx, { ...run, status: "completed", conclusion });
        return result.rowCount === 1;
      }),
    }, req.headers.get("authorization"), parsed.data.conclusion), { headers });
  } catch (e) { if (e instanceof CiCallbackRefused) return Response.json({ error: "callback_refused" }, { status: 403, headers }); throw e; }
}
