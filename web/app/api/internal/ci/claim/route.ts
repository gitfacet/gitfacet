import { consumeCiRun } from "@/lib/server/ci-lifecycle";
import { syncCiCheckRun } from "@/lib/server/ci-check-runs";
import { z } from "zod";
import { claimCiJob, CiClaimRefused } from "@/lib/ci-claim-service";
import { dbRun } from "@/lib/server/ci-db";
import { query, withTransaction } from "@/lib/server/db";
import { runnerTarget } from "@/lib/server/ci-secrets";
import { readableRepo } from "@/lib/server/repo-write";
import { machineClient } from "@/lib/server/session";
import { gatewayUrl } from "@/lib/server/env";
import { CiJobOidcNotConfiguredError } from "@/lib/ci-job-oidc";
import { mintIdToken } from "@/lib/server/ci-job-oidc";

const input = z.strictObject({ job_id: z.string().regex(/^[0-9A-HJKMNP-TV-Z]{26}$/), oidc_token: z.union([z.string().min(1), z.strictObject({ value: z.string().min(1) })]) });
const headers = { "Cache-Control": "no-store" };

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
        const current = await runnerTarget(target.repo, run.secrets_from);
        if (current.provider !== run.runner_provider || current.repoName !== run.runner_repo || current.org.toLowerCase() !== run.runner_org.toLowerCase() || current.installationId !== run.runner_installation_id) {
          throw new CiClaimRefused();
        }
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
    if (e instanceof CiClaimRefused) return Response.json({ error: "claim_refused" }, { status: 403, headers });
    // A key that is set but unusable. The run stays queued until its deadline.
    if (e instanceof CiJobOidcNotConfiguredError) {
      console.error("CI job identity unavailable:", e.message);
      return Response.json({ error: "ci_job_oidc_not_configured" }, { status: 503, headers });
    }
    throw e;
  }
}
