import "server-only";
import { CiClaimRefused, claimVerifiedRun } from "../ci-claim-service";
import { safeJobEnvName } from "../ci-secret-policy";
import type { CiRun } from "../ci-dispatch";
import { mintIdToken } from "./ci-job-oidc";
import { appUrl } from "./auth";
import { syncCiCheckRun } from "./ci-check-runs";
import { dbRun } from "./ci-db";
import { consumePoolRun, holdsLease, sealedPoolSecrets, type Runner } from "./ci-runner-pools";
import { query, withTransaction } from "./db";
import { gatewayUrl } from "./env";
import { readableRepo } from "./repo-write";
import { machineClient } from "./session";

type RepoRow = { org_id: string; slug: string; storage_provider: string; storage_org: string; storage_repo_name: string; repo_slug: string; github_repo: string };

/** Claim of the Runner Protocol: the guards of claimCiJob, with a lease instead of an OIDC token. */
export async function claimPoolJob(runner: Runner, input: { job_id: string; lease_id: string }) {
  const now = new Date();
  const { rows: [stored] } = await query("SELECT * FROM ci_runs WHERE job_id=$1 AND workspace_id=$2 AND runner_pool_id=$3", [input.job_id, runner.workspace_id, runner.pool_id]);
  const run = stored ? dbRun(stored) : null;
  if (!holdsLease(run, runner, input.lease_id, now)) throw new CiClaimRefused();

  let sealed: Awaited<ReturnType<typeof sealedPoolSecrets>> = {};
  const { job, id_token, allowlist_json, ...claim } = await claimVerifiedRun({
    async loadMain(current) {
      const main = await loadMain(current);
      // Read before the run is consumed: a database error must not lose the job.
      const declared = current.secrets_from ? main.model.perms[current.secrets_from]?.folder.secrets_ci ?? [] : [];
      if (current.secrets_from) {
        sealed = await sealedPoolSecrets({ query }, { workspaceId: runner.workspace_id, poolId: runner.pool_id, repoId: current.repo_id, folder: current.secrets_from }, declared);
      }
      return main;
    },
    closeRefused: (current) => withTransaction(async (tx) => {
      const refused = await tx.query("UPDATE ci_runs SET status='refused', conclusion='refused', reason='claim_refused', ci_minutes_reserved=0, finished_at=now() WHERE job_id=$1 AND status='queued'", [current.job_id]);
      if (refused.rowCount) await syncCiCheckRun(tx, { ...current, status: "refused" });
    }),
    consume: (current, _githubRunId, hash, jti, at) => withTransaction((tx) => consumePoolRun(tx, runner, input.lease_id, current, hash, jti, at)),
    mintJwt: async (machineId, seconds, claims) => machineClient().mintJwt(machineId, seconds, undefined, claims),
    mintIdToken,
  }, run, null, now);
  const names = allowlist_json.filter(safeJobEnvName);
  return {
    ...claim,
    image: job.image ?? null,
    env: job.env ?? {},
    allowlist_json: names,
    sealed_secrets: Object.fromEntries(Object.entries(sealed).filter(([name]) => names.includes(name))),
    id_token: id_token!,
    callback_url: `${appUrl()}/api/internal/ci/callback`,
  };
}

/** Rights, workflow and clone address at the current head of main. */
async function loadMain(run: CiRun) {
  const { rows: [row] } = await query<RepoRow>("SELECT w.org_id, w.slug, r.* FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id WHERE r.id=$1 AND r.workspace_id=$2", [run.repo_id, run.workspace_id]);
  if (!row) throw new CiClaimRefused();
  const target = await readableRepo(row.org_id, run.repo_id);
  if (target instanceof Response) throw new CiClaimRefused();
  const head = await target.deps.loadHead();
  const workflowPath = run.workflow_dir ? `${run.workflow_dir}/.gitfacet/ci.yaml` : ".gitfacet/ci.yaml";
  const workflowText = await target.deps.readText(head.sha, workflowPath);
  const service = head.model.org.directory?.find((entry) => entry.name === run.agent_identity && entry.type === "service");
  if (!service?.sub) throw new CiClaimRefused();
  const { rows: [machine] } = await query<{ machine_id: string }>("SELECT machine_id FROM workspace_service_accounts WHERE machine_id=$1 AND workspace_id=$2 AND repo_id=$3", [service.sub, run.workspace_id, run.repo_id]);
  if (!machine) throw new CiClaimRefused();
  const managed = row.storage_provider === "managed_github";
  return {
    model: head.model, workflowText, workflowPath, machineId: machine.machine_id,
    upstreamRepo: managed ? `${row.storage_org}/${row.storage_repo_name}` : row.github_repo,
    cloneUrl: `${gatewayUrl()}/${managed ? `${row.slug}/${row.repo_slug}` : `${row.slug}/gh/${row.github_repo}`}.git`,
  };
}
