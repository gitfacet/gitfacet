import "server-only";
import { claimVerifiedRun } from "../ci-claim-service";
import { safeJobEnvName } from "../ci-secret-policy";
import { mintIdToken } from "./ci-job-oidc";
import { appUrl } from "./auth";
import { loadMain } from "./ci-claim-main";
import { dbRun } from "./ci-db";
import { claimLeasedRun, consumePoolRun, refusePoolRun, sealedPoolSecrets, type Runner } from "./ci-runner-pools";
import { query, withTransaction } from "./db";
import { machineClient } from "./session";

/** Claim of the Runner Protocol: the guards of claimCiJob, with a lease instead of an OIDC token. */
export async function claimPoolJob(runner: Runner, input: { job_id: string; lease_id: string }) {
  const now = new Date();
  const { rows: [stored] } = await query("SELECT * FROM ci_runs WHERE job_id=$1 AND workspace_id=$2 AND runner_pool_id=$3", [input.job_id, runner.workspace_id, runner.pool_id]);

  let sealed: Awaited<ReturnType<typeof sealedPoolSecrets>> = {};
  const { job, id_token, allowlist_json, ...claim } = await claimLeasedRun({ query }, runner, stored ? dbRun(stored) : null, input.lease_id, now, (run) => claimVerifiedRun({
    loadMain,
    async beforeConsume(current, allowlist) {
      if (!current.secrets_from) return;
      sealed = await sealedPoolSecrets({ query }, { workspaceId: runner.workspace_id, poolId: runner.pool_id, repoId: current.repo_id, folder: current.secrets_from }, allowlist);
    },
    closeRefused: (current) => withTransaction((tx) => refusePoolRun(tx, runner, input.lease_id, current)),
    consume: (current, _githubRunId, hash, jti, at) => withTransaction((tx) => consumePoolRun(tx, runner, input.lease_id, current, hash, jti, at)),
    mintJwt: async (machineId, seconds, claims) => machineClient().mintJwt(machineId, seconds, undefined, claims),
    mintIdToken,
  }, run, null, now));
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
