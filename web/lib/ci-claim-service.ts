import { createHash, randomBytes } from "node:crypto";
import { verifyCiOidcToken, type CiOidcOptions } from "./ci-oidc.ts";
import { foldersReadableBy, parseCiWorkflow, workflowDigest } from "./ci-workflow.ts";
import { resolve, type RepoModel } from "./acl.ts";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo } from "./ci-runners.ts";
import type { CiRun } from "./ci-dispatch.ts";
export class CiClaimRefused extends Error { constructor() { super("claim_refused"); this.name = "CiClaimRefused"; } }
export type CiClaimDeps = {
  loadRun(jobId: string): Promise<CiRun | null>;
  loadMain(run: CiRun): Promise<{ model: RepoModel; workflowText: string; workflowPath: string; cloneUrl: string; upstreamRepo: string; machineId: string }>;
  closeRefused(run: CiRun): Promise<void>;
  consume(run: CiRun, githubRunId: number, callbackHash: string, jti: string, now: Date): Promise<boolean>;
  mintJwt(machineId: string, seconds: number, claims: Record<string, unknown>): Promise<{ token: string }>;
  oidc?: CiOidcOptions;
  now?: () => Date;
};
const sha256 = (s: string) => createHash("sha256").update(s).digest("hex");
export async function claimCiJob(deps: CiClaimDeps, input: { job_id: string; oidc_token: string | { value: string } }) {
  const now = deps.now?.() ?? new Date();
  const run = await deps.loadRun(input.job_id);
  if (!run || run.status !== "queued" || run.github_run_id != null || run.claim_deadline.getTime() < now.getTime()) throw new CiClaimRefused();
  const jwt = typeof input.oidc_token === "string" ? input.oidc_token : input.oidc_token.value;
  let oidc: Awaited<ReturnType<typeof verifyCiOidcToken>>;
  try { oidc = await verifyCiOidcToken(jwt, { runner_org: run.runner_org, runner_repo: run.runner_repo, now: Math.floor(now.getTime() / 1000) }, deps.oidc); } catch { throw new CiClaimRefused(); }
  let main: Awaited<ReturnType<CiClaimDeps["loadMain"]>>;
  try { main = await deps.loadMain(run); } catch { await deps.closeRefused(run); throw new CiClaimRefused(); }
  let job;
  try { job = parseCiWorkflow(main.workflowPath, main.workflowText, run.workflow_dir).jobs[run.job_name]; } catch { job = undefined; }
  const expectedRepo = run.secrets_from ? deriveSecretRunnerRepo(run.workspace_id, run.repo_id, run.secrets_from) : deriveNoSecretRunnerRepo(run.workspace_id, run.repo_id);
  const recordedScope = new Set(run.log_scope_folders);
  const invalid = !job || job.as !== run.agent_identity || (job.secrets_from ?? undefined) !== (run.secrets_from ?? undefined) || workflowDigest(job) !== run.workflow_digest || run.runner_repo !== expectedRepo ||
    (job.secrets_from && resolve(main.model, job.as, job.secrets_from, "dir").role === "none") ||
    foldersReadableBy(main.model, job?.as ?? "").some((folder) => !recordedScope.has(folder) || [run.trigger_identity, ...(run.branch_pushers ?? [])].some((identity) => resolve(main.model, identity, folder, "dir").role === "none"));
  if (invalid) { await deps.closeRefused(run); throw new CiClaimRefused(); }
  const callback_token = randomBytes(32).toString("base64url"); const jti = randomBytes(16).toString("hex");
  const { token } = await deps.mintJwt(main.machineId, 900, { ci_job_id: run.job_id, ci_head_sha: run.head_sha, ci_workspace_id: run.workspace_id, ci_repo: main.upstreamRepo, jti, ci_single_use: true });
  let consumed = false;
  try { consumed = await deps.consume(run, oidc.run_id, sha256(callback_token), jti, now); } catch (error) { if ((error as { code?: string }).code !== "23505") throw error; }
  if (!consumed) throw new CiClaimRefused();
  const allowlist_json = job!.secrets_from ? main.model.perms[job!.secrets_from]?.folder.secrets_ci ?? [] : [];
  return { token, clone_url: main.cloneUrl, head_sha: run.head_sha, timeout_minutes: job!.timeout_minutes, commands_b64: Buffer.from(job!.run.join("\n"), "utf8").toString("base64"), allowlist_json, callback_token };
}
