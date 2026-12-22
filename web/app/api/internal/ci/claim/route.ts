import { verifiedCiCaller } from "@/lib/server/ci-caller";
import { consumeCiRun } from "@/lib/server/ci-lifecycle";
import { syncCiCheckRun } from "@/lib/server/ci-check-runs";
import { z } from "zod";
import { claimCiJob, CiClaimRefused } from "@/lib/ci-claim-service";
import { dbRun } from "@/lib/server/ci-db";
import { query, withTransaction } from "@/lib/server/db";
import { runnerTarget } from "@/lib/server/ci-secrets";
import { readCiRepo } from "@/lib/server/repo-write";
import { machineClient } from "@/lib/server/session";
import { issuerUrl } from "@/lib/server/auth";
import { gatewayUrl } from "@/lib/server/env";

const input = z.strictObject({ job_id: z.string().regex(/^[0-9A-HJKMNP-TV-Z]{26}$/), oidc_token: z.union([z.string().min(1), z.strictObject({ value: z.string().min(1) })]) });
const headers = { "Cache-Control": "no-store" };

export async function POST(req: Request) {
  const parsed = input.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return Response.json({ error: "claim_refused" }, { status: 403, headers });
  try {
    const result = await claimCiJob({
      loadRun: async (jobId) => { const r = await query("SELECT * FROM ci_runs WHERE job_id=$1", [jobId]); return r.rows[0] ? dbRun(r.rows[0] as Record<string, unknown>) : null; },
      loadMain: async (run) => {
        const { rows: [row] } = await query<any>(`SELECT w.org_id,w.slug,r.*,j.trigger_subject FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id JOIN ci_runs j ON j.repo_id=r.id AND j.workspace_id=w.id WHERE r.id=$1 AND r.workspace_id=$2 AND j.job_id=$3`, [run.repo_id, run.workspace_id, run.job_id]);
        if (!row?.trigger_subject) throw new CiClaimRefused();
        const caller = await verifiedCiCaller(row.trigger_subject, issuerUrl(), query);
        if (!caller) throw new CiClaimRefused();
        const head = await readCiRepo(row.org_id, run.repo_id, caller, run.branch_pushers);
        if (!head) throw new CiClaimRefused();
        const current = await runnerTarget(head.repo, run.secrets_from);
        if (current.provider !== run.runner_provider || current.repoName !== run.runner_repo || current.org.toLowerCase() !== run.runner_org.toLowerCase() || current.installationId !== run.runner_installation_id) {
          throw new CiClaimRefused();
        }
        const workflowPath = run.workflow_dir ? `${run.workflow_dir}/.gitfacet/ci.yaml` : ".gitfacet/ci.yaml";
        const grant = head.jobs[workflowPath]?.[run.job_name];
        const workflowText = head.files[workflowPath];
        if (!grant || !workflowText || grant.agent !== run.agent_identity) throw new CiClaimRefused();
        const machine = await query<{ machine_id: string }>("SELECT machine_id FROM workspace_service_accounts WHERE machine_id = $1 AND workspace_id = $2 AND repo_id = $3", [grant.machine_id, run.workspace_id, run.repo_id]);
        const machineId = machine.rows[0]?.machine_id;
        if (!machineId) throw new CiClaimRefused();
        const upstreamRepo = row.storage_provider === "managed_github" ? `${row.storage_org}/${row.storage_repo_name}` : row.github_repo;
        const clonePath = row.storage_provider === "managed_github" ? `${row.slug}/${row.repo_slug}.git` : `${row.slug}/gh/${row.github_repo}.git`;
        return { grant, model: head.model, workflowText, workflowPath, cloneUrl: `${gatewayUrl()}/${clonePath}`, upstreamRepo, machineId };
      },
      closeRefused: (run) => withTransaction(async (tx) => {
        const refused = await tx.query("UPDATE ci_runs SET status='refused', conclusion='refused', reason='claim_refused', ci_minutes_reserved=0, finished_at=now() WHERE job_id=$1 AND status='queued'", [run.job_id]);
        if (refused.rowCount) await syncCiCheckRun(tx, { ...run, status: "refused" });
      }),
      consume: (...args) => withTransaction(tx => consumeCiRun(tx, ...args)),
      mintJwt: async (machineId, seconds, claims) => machineClient().mintJwt(machineId, seconds, undefined, claims),
    }, parsed.data);
    return Response.json(result, { headers });
  } catch (e) { if (e instanceof CiClaimRefused) return Response.json({ error: "claim_refused" }, { status: 403, headers }); throw e; }
}
