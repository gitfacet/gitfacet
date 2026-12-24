import { createHash, randomBytes } from "node:crypto";
import { verifyFlyCiOidcToken, verifyCiOidcToken, type CiOidcOptions } from "./ci-oidc.ts";
import { envShadowsSecret, jobScopeFolders, parseCiWorkflow, type CiJob } from "./ci-workflow.ts";
import { resolve, type RepoModel } from "./acl.ts";
import { poolTarget, runnerName } from "./ci-provider.ts";
import { dispatchDigest, type CiRun } from "./ci-dispatch.ts";
export class CiClaimRefused extends Error { constructor() { super("claim_refused"); this.name = "CiClaimRefused"; } }
export type CiClaimDeps = {
  loadRun(jobId: string): Promise<CiRun | null>;
  /** Throws CiClaimRefused when main no longer allows the job. Any other error keeps the run queued. */
  loadMain(run: CiRun): Promise<{ model: RepoModel; workflowText: string; workflowPath: string; cloneUrl: string; upstreamRepo: string; machineId: string }>;
  closeRefused(run: CiRun): Promise<void>;
  /** Reads what the job needs once every guard has passed. An error stops the claim and keeps the run queued. */
  beforeConsume?(run: CiRun, allowlist: string[]): Promise<void>;
  consume(run: CiRun, githubRunId: number | null, callbackHash: string, jti: string, now: Date): Promise<boolean>;
  mintJwt(machineId: string, seconds: number, claims: Record<string, unknown>): Promise<{ token: string }>;
  oidc?: CiOidcOptions;
  flyAudience?: string;
  /** Mints the federated identity of the job, if it gets one. GitHub Actions has its own. */
  mintIdToken?(run: CiRun, now: Date): string | undefined;
  now?: () => Date;
};
const sha256 = (s: string) => createHash("sha256").update(s).digest("hex");
export async function claimCiJob(deps: CiClaimDeps, input: { job_id: string; oidc_token: string | { value: string } }) {
  const now = deps.now?.() ?? new Date();
  const run = await deps.loadRun(input.job_id);
  if (!run || run.status !== "queued" || run.github_run_id != null || run.claim_deadline.getTime() < now.getTime()) throw new CiClaimRefused();
  const jwt = typeof input.oidc_token === "string" ? input.oidc_token : input.oidc_token.value;
  let githubRunId: number | null = null;
  const timestamp = Math.floor(now.getTime() / 1000);
  try {
    if (run.runner_provider === "fly" || run.runner_provider === "mock") {
      if (!run.runner_machine_id) throw new CiClaimRefused();
      await verifyFlyCiOidcToken(jwt, {
        org: run.runner_org, app_name: run.runner_repo, machine_id: run.runner_machine_id,
        audience: deps.flyAudience, now: timestamp,
      }, deps.oidc);
    } else if (run.runner_provider === "github_byo") {
      const identity = await verifyCiOidcToken(jwt, { runner_org: run.runner_org, runner_repo: run.runner_repo, now: timestamp }, deps.oidc);
      githubRunId = identity.run_id;
    } else throw new CiClaimRefused();
  } catch { throw new CiClaimRefused(); }
  const { job, id_token, ...claim } = await claimVerifiedRun(deps, run, githubRunId, now);
  // The bootstrapper of a BYO repository predates workflow v2: `env` travels in the commands.
  if (run.runner_provider === "github_byo") return { ...claim, commands_b64: encodeCommands([...exportLines(job), ...job.run]) };
  return { ...claim, env: job.env ?? {}, ...(id_token === undefined ? {} : { id_token }) };
}
const encodeCommands = (lines: string[]) => Buffer.from(lines.join("\n"), "utf8").toString("base64");
const exportLines = (job: CiJob) => Object.entries(job.env ?? {}).map(([name, value]) => `export ${name}='${value.replaceAll("'", "'\\''")}'`);

/** The guards every provider shares, once the runner has proved its identity. */
export async function claimVerifiedRun(deps: Omit<CiClaimDeps, "loadRun">, run: CiRun, githubRunId: number | null, now: Date) {
  let main: Awaited<ReturnType<CiClaimDeps["loadMain"]>>;
  try { main = await deps.loadMain(run); } catch (error) {
    // Only a refusal is final. After an outage of the database or of GitHub, the run stays queued.
    if (error instanceof CiClaimRefused) await deps.closeRefused(run);
    throw error;
  }
  let job;
  try { job = parseCiWorkflow(main.workflowPath, main.workflowText, run.workflow_dir).jobs[run.job_name]; } catch { job = undefined; }
  if (job && envShadowsSecret(job, main.model)) job = undefined;
  const expectedRepo = run.runner_provider === "pool" ? poolTarget(run.runner_pool_id ?? undefined).repoName : runnerName(run.runner_provider, run.workspace_id, run.repo_id, run.secrets_from);
  // Log reads always check the workflow folder, so runs recorded without it stay claimable.
  const recordedScope = new Set([run.workflow_dir, ...run.log_scope_folders]);
  const invalid = !job || job.as !== run.agent_identity || (job.secrets_from ?? undefined) !== (run.secrets_from ?? undefined) || dispatchDigest(job, main.model, run.runner_provider) !== run.workflow_digest || run.runner_repo !== expectedRepo ||
    (job.secrets_from && resolve(main.model, job.as, job.secrets_from, "dir").role === "none") ||
    jobScopeFolders(main.model, job?.as ?? "", run.workflow_dir).some((folder) => !recordedScope.has(folder) || [run.trigger_identity, ...(run.branch_pushers ?? [])].some((identity) => resolve(main.model, identity, folder, "dir").role === "none"));
  if (invalid) { await deps.closeRefused(run); throw new CiClaimRefused(); }
  const callback_token = randomBytes(32).toString("base64url"); const jti = randomBytes(16).toString("hex");
  const { token } = await deps.mintJwt(main.machineId, 900, { ci_job_id: run.job_id, ci_head_sha: run.head_sha, ci_workspace_id: run.workspace_id, ci_repo: main.upstreamRepo, jti, ci_single_use: true });
  // Before the run is consumed: a missing signing key must not lose the job.
  const id_token = run.runner_provider === "github_byo" ? undefined : deps.mintIdToken?.(run, now);
  const allowlist_json = job!.secrets_from ? main.model.perms[job!.secrets_from]?.folder.secrets_ci ?? [] : [];
  // Outside the refusals above, for the same reason: an error here leaves the run queued.
  await deps.beforeConsume?.(run, allowlist_json);
  let consumed = false;
  try { consumed = await deps.consume(run, githubRunId, sha256(callback_token), jti, now); } catch (error) { if ((error as { code?: string }).code !== "23505") throw error; }
  if (!consumed) throw new CiClaimRefused();
  return { token, clone_url: main.cloneUrl, head_sha: run.head_sha, timeout_minutes: job!.timeout_minutes, commands_b64: encodeCommands(job!.run), allowlist_json, callback_token, id_token, job: job! };
}
