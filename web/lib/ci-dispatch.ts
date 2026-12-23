import type { CiProvider, RunnerTarget } from "./ci-provider.ts";
import { createHash, randomBytes } from "node:crypto";
import { foldersReadableBy, jobScopeFolders, type CiJob, workflowDigest } from "./ci-workflow.ts";
import type { RepoModel } from "./acl.ts";
import { resolve } from "./acl.ts";

export type CiRunStatus = "queued" | "running" | "completed" | "skipped" | "refused" | "cancelled";
export type CiRun = {
  runner_provider: CiProvider; runner_machine_id?: string;
  job_id: string; workspace_id: string; repo_id: string; trigger_event: string; ref: string; head_sha: string;
  job_name: string; workflow_dir: string; workflow_digest: string; secrets_from?: string; trigger_identity: string;
  branch_pushers: string[]; agent_identity: string; runner_repo: string; runner_org: string; runner_installation_id: number;
  log_scope_folders: string[]; status: CiRunStatus; conclusion?: string; reason?: string; github_run_id?: number;
  claim_deadline: Date; timeout_minutes: number; ci_minutes_reserved: number; ci_minutes_used: number; pr_number?: number;
  created_at: Date; started_at?: Date; finished_at?: Date;
  runner_pool_id?: string | null; runner_id?: string | null; requested_labels?: string[] | null; requested_image?: string | null;
  lease_id?: string | null; lease_expires_at?: Date | string | null;
};
/** Why an authorized job cannot run on the runner its labels select. */
export type RunnerRefusal = "ci_runner_not_configured" | "image_requires_pool" | "env_shadows_secret";
export type DispatchModel = RepoModel & { workspaceId?: string; repoId?: string; workspace?: { id: string; ci_monthly_minutes_limit?: number } };
export type DispatchInput = {
  model: DispatchModel; job: CiJob; workflowDir: string; workspaceId: string; repoId: string; ref: string; headSha: string;
  triggerEvent: "push:main" | "push:branch" | "pull_request"; triggerIdentity: string; unmergedCommits?: string[]; unmergedCommitsTruncated?: boolean;
  branchPushers?: { commit_sha: string; pusher_identity: string }[]; explicitApproval?: boolean; runner: RunnerTarget;
  now?: Date; usedThisMonth?: number; inFlightReserved?: number; monthlyLimit?: number; pr_number?: number;
};
export type DispatchResult = { run: CiRun; dispatched: boolean };
const id = () => {
  const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  const timestamp = BigInt(Date.now()) & ((1n << 48n) - 1n);
  const random = randomBytes(10);
  let value = timestamp << 80n;
  for (const byte of random) value = (value << 8n) | BigInt(byte);
  let out = "";
  for (let i = 0; i < 26; i++) {
    const shift = BigInt((25 - i) * 5);
    out += alphabet[Number((value >> shift) & 31n)];
  }
  return out;
};
const safeReason = new Set(["missing_provenance", "dispatch_unauthorized", "quota_exceeded", "paths_unmatched",
  "ci_runner_not_configured", "image_requires_pool", "env_shadows_secret"]);
function roleRead(model: RepoModel, identity: string, folder: string) { return resolve(model, identity, folder, "dir").role !== "none"; }
// Fly injects before claim. Refuse an already booted machine if its bindings
// drifted, even if the workflow YAML itself has not changed.
export function dispatchDigest(job: CiJob, model: RepoModel, provider: CiProvider) {
  const digest = workflowDigest(job);
  if (!job.secrets_from || provider === "github_byo") return digest;
  const names = [...(model.perms[job.secrets_from]?.folder.secrets_ci ?? [])].sort();
  return createHash("sha256").update([digest, ...names].join("\0")).digest("hex");
}

function makeRun(input: DispatchInput, status: CiRunStatus, reason?: string): CiRun {
  const now = input.now ?? new Date();
  return {
    job_id: id(),
    workspace_id: input.workspaceId,
    repo_id: input.repoId,
    trigger_event: input.triggerEvent,
    ref: input.ref,
    head_sha: input.headSha,
    job_name: input.job.id ?? "job",
    workflow_dir: input.workflowDir,
    workflow_digest: dispatchDigest(input.job, input.model, input.runner.provider),
    ...(input.job.secrets_from ? { secrets_from: input.job.secrets_from } : {}),
    trigger_identity: input.triggerIdentity,
    branch_pushers: input.explicitApproval || input.triggerEvent === "push:main" ? [] : [...new Set((input.branchPushers ?? []).map((p) => p.pusher_identity))],
    agent_identity: input.job.as,
    runner_provider: input.runner.provider,
    runner_repo: input.runner.repoName,
    runner_org: input.runner.org,
    runner_installation_id: input.runner.installationId,
    log_scope_folders: jobScopeFolders(input.model, input.job.as, input.workflowDir),
    status,
    ...(status === "skipped" ? { conclusion: "skipped" } : {}),
    ...(reason ? { reason } : {}),
    claim_deadline: new Date(now.getTime() + 10 * 60_000),
    timeout_minutes: input.job.timeout_minutes,
    ci_minutes_reserved: status === "queued" ? input.job.timeout_minutes : 0,
    ci_minutes_used: 0,
    ...(input.pr_number !== undefined ? { pr_number: input.pr_number } : {}),
    created_at: now,
  };
}
export function authorizeDispatch(input: DispatchInput): DispatchResult {
  const scope = jobScopeFolders(input.model, input.job.as, input.workflowDir);
  // Not `scope`: it also holds the workflow folder, which the agent may be unable to read.
  if (input.job.secrets_from && !foldersReadableBy(input.model, input.job.as).includes(input.job.secrets_from)) return { run: makeRun(input, "skipped", "dispatch_unauthorized"), dispatched: false };
  if (scope.some((folder) => !roleRead(input.model, input.triggerIdentity, folder))) return { run: makeRun(input, "skipped", "dispatch_unauthorized"), dispatched: false };
  if (!input.explicitApproval && (input.triggerEvent === "push:branch" || input.triggerEvent === "pull_request")) {
    const known = new Map((input.branchPushers ?? []).map((p) => [p.commit_sha, p.pusher_identity]));
    if (!(input.unmergedCommits?.length) || input.unmergedCommitsTruncated || (input.unmergedCommits ?? []).some((sha) => !known.has(sha))) return { run: makeRun(input, "skipped", "missing_provenance"), dispatched: false };
    if ([...known.values()].some((pusher) => scope.some((folder) => !roleRead(input.model, pusher, folder)))) return { run: makeRun(input, "skipped", "dispatch_unauthorized"), dispatched: false };
  }
  const limit = input.monthlyLimit ?? input.model.workspace?.ci_monthly_minutes_limit ?? 2000;
  if ((input.usedThisMonth ?? 0) + (input.inFlightReserved ?? 0) + input.job.timeout_minutes > limit) return { run: makeRun(input, "skipped", "quota_exceeded"), dispatched: false };
  return { run: makeRun(input, "queued"), dispatched: true };
}
/** Records an authorized job as skipped. An authorization refusal keeps its own reason. */
export function refuseDispatch(result: DispatchResult, reason: RunnerRefusal | undefined): DispatchResult {
  if (!reason || !result.dispatched) return result;
  return { run: { ...result.run, status: "skipped", conclusion: "skipped", reason, ci_minutes_reserved: 0 }, dispatched: false };
}
export function serializeCiRun(run: CiRun) {
  return { job_id: run.job_id, trigger_event: run.trigger_event, ref: run.ref, head_sha: run.head_sha, job_name: run.job_name, workflow_digest: run.workflow_digest, status: run.status, conclusion: run.conclusion ?? null, reason: safeReason.has(run.reason ?? "") ? run.reason : null, github_run_id: run.github_run_id ?? null, timeout_minutes: run.timeout_minutes, ci_minutes_used: run.ci_minutes_used, created_at: run.created_at.toISOString(), started_at: run.started_at?.toISOString() ?? null, finished_at: run.finished_at?.toISOString() ?? null, pr_number: run.pr_number ?? null };
}
