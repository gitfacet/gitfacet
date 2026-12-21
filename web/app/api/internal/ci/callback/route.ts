import { z } from "zod";
import { callbackCiJob, CiCallbackRefused } from "@/lib/ci-callback-service";
import { dbRun } from "@/lib/server/ci-db";
import { query } from "@/lib/server/db";
export async function POST(req: Request) {
  const parsed = z.strictObject({ conclusion: z.enum(["success", "failure", "cancelled", "timed_out"]) }).safeParse(await req.json().catch(() => null)); const headers = { "Cache-Control": "no-store" };
  if (!parsed.success) return Response.json({ error: "callback_refused" }, { status: 403, headers });
  async function syncCheckRun(run: any, conclusion: string) {
    if (!run.pr_number) return;
    const { rows: [pr] } = await query<{ revision: string }>("SELECT revision FROM pull_requests WHERE workspace_id=$1 AND repo_id=$2 AND number=$3", [run.workspace_id, run.repo_id, run.pr_number]);
    if (!pr) return;
    const mapped = conclusion === "success" ? "success" : conclusion === "failure" ? "failure" : conclusion === "cancelled" || conclusion === "timed_out" ? "cancelled" : "skipped";
    await query(`INSERT INTO check_runs(workspace_id,repo_id,number,revision,producer,run_key,name,inputs,state,conclusion) VALUES($1,$2,$3,$4,'gitfacet-ci',$5,$6,$7,'completed',$8) ON CONFLICT (workspace_id,repo_id,number,revision,producer,run_key) DO UPDATE SET inputs=EXCLUDED.inputs,state='completed',conclusion=EXCLUDED.conclusion`, [run.workspace_id, run.repo_id, run.pr_number, pr.revision, run.job_id, run.job_name, JSON.stringify({ job_id: run.job_id, head_sha: run.head_sha }), mapped]);
  }
  try {
    return Response.json(await callbackCiJob({
      loadRunningByHash: async (hash) => { const r = await query("SELECT * FROM ci_runs WHERE callback_token_hash=$1 AND status='running'", [hash]); return r.rows[0] ? dbRun(r.rows[0] as Record<string, unknown>) : null; },
      complete: async (run, conclusion, used, now) => { const r = await query("UPDATE ci_runs SET status='completed', conclusion=$1, ci_minutes_used=$2, ci_minutes_reserved=0, callback_token_hash=NULL, finished_at=$3 WHERE job_id=$4 AND status='running' RETURNING job_id", [conclusion, used, now, run.job_id]); return r.rows.length === 1; },
      syncCheckRun,
    }, req.headers.get("authorization"), parsed.data.conclusion), { headers });
  } catch (e) { if (e instanceof CiCallbackRefused) return Response.json({ error: "callback_refused" }, { status: 403, headers }); throw e; }
}
