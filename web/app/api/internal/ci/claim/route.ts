import { z } from "zod";
import { claimCiJob, CiClaimRefused } from "@/lib/ci-claim-service";
import { dbRun } from "@/lib/server/ci-db";
import { query } from "@/lib/server/db";
import { readableRepo } from "@/lib/server/repo-write";
import { machineClient } from "@/lib/server/session";
import { gatewayUrl } from "@/lib/server/env";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo } from "@/lib/ci-runners";

const input = z.strictObject({ job_id: z.string().regex(/^[0-9A-HJKMNP-TV-Z]{26}$/), oidc_token: z.union([z.string().min(1), z.strictObject({ value: z.string().min(1) })]) });
const headers = { "Cache-Control": "no-store" };

async function syncCheckRun(run: any, state: "queued" | "running" | "completed", conclusion?: string) {
  if (!run.pr_number) return;
  const { rows: [pr] } = await query<{ revision: string }>("SELECT revision FROM pull_requests WHERE workspace_id=$1 AND repo_id=$2 AND number=$3", [run.workspace_id, run.repo_id, run.pr_number]);
  if (!pr) return;
  const mapped = conclusion === "success" ? "success" : conclusion === "failure" ? "failure" : conclusion === "cancelled" || conclusion === "timed_out" || conclusion === "refused" ? "cancelled" : conclusion === "skipped" ? "skipped" : null;
  await query(
    `INSERT INTO check_runs(workspace_id,repo_id,number,revision,producer,run_key,name,inputs,state,conclusion)
     VALUES($1,$2,$3,$4,'gitfacet-ci',$5,$6,$7,$8,$9)
     ON CONFLICT (workspace_id,repo_id,number,revision,producer,run_key)
     DO UPDATE SET inputs=EXCLUDED.inputs,state=EXCLUDED.state,conclusion=EXCLUDED.conclusion`,
    [run.workspace_id, run.repo_id, run.pr_number, pr.revision, run.job_id, run.job_name, JSON.stringify({ job_id: run.job_id, head_sha: run.head_sha }), state, mapped],
  );
}

export async function POST(req: Request) {
  const parsed = input.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return Response.json({ error: "claim_refused" }, { status: 403, headers });
  try {
    const result = await claimCiJob({
      loadRun: async (jobId) => { const r = await query("SELECT * FROM ci_runs WHERE job_id=$1", [jobId]); return r.rows[0] ? dbRun(r.rows[0] as Record<string, unknown>) : null; },
      loadMain: async (run) => {
        const { rows: [row] } = await query<any>(`SELECT w.org_id,w.slug,r.* FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id WHERE r.id=$1 AND r.workspace_id=$2`, [run.repo_id, run.workspace_id]);
        if (!row) throw new CiClaimRefused();
        const target = await readableRepo(row.org_id, run.repo_id);
        if (target instanceof Response) throw new CiClaimRefused();
        const head = await target.deps.loadHead();
        const workflowPath = run.workflow_dir ? `${run.workflow_dir}/.gitfacet/ci.yaml` : ".gitfacet/ci.yaml";
        const machineEntry = head.model.org.directory?.find((entry) => entry.name === run.agent_identity && entry.type === "service");
        const workflowText = await target.deps.readText(head.sha, workflowPath);
        const machine = machineEntry?.sub ? await query<{ machine_id: string }>("SELECT machine_id FROM workspace_service_accounts WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3", [machineEntry.sub, run.workspace_id, run.repo_id]) : { rows: [] as { machine_id: string }[] };
        const machineId = machine.rows[0]?.machine_id;
        if (!machineId) throw new CiClaimRefused();
        const upstreamRepo = row.storage_provider === "managed_github" ? `${row.storage_org}/${row.storage_repo_name}` : row.github_repo;
        const clonePath = row.storage_provider === "managed_github" ? `${row.slug}/${row.repo_slug}.git` : `${row.slug}/gh/${row.github_repo}.git`;
        return { model: head.model, workflowText, workflowPath, cloneUrl: `${gatewayUrl()}/${clonePath}`, upstreamRepo, machineId };
      },
      closeRefused: async (run) => { await query("UPDATE ci_runs SET status='refused', conclusion='refused', reason='claim_refused', ci_minutes_reserved=0, finished_at=now() WHERE job_id=$1 AND status='queued'", [run.job_id]); await syncCheckRun(run, "completed", "refused"); },
      consume: async (run, githubRunId, callbackHash, jti, now) => { const result = await query("UPDATE ci_runs SET status='running', github_run_id=$1, callback_token_hash=$2, git_token_jti=$3, started_at=$4 WHERE job_id=$5 AND status='queued' AND github_run_id IS NULL AND claim_deadline >= $4 RETURNING job_id", [githubRunId, callbackHash, jti, now, run.job_id]); if (result.rows[0]) await syncCheckRun(run, "running"); return result.rows.length === 1; },
      mintJwt: async (machineId, seconds, claims) => machineClient().mintJwt(machineId, seconds, undefined, claims),
    }, parsed.data);
    return Response.json(result, { headers });
  } catch (e) { if (e instanceof CiClaimRefused) return Response.json({ error: "claim_refused" }, { status: 403, headers }); throw e; }
}
