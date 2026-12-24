// What a claim reads at the current head of main, and how its failures are answered. Runs of every
// provider go through here. A refusal is final: it closes the run and revokes an ephemeral runner.
// So only a fact about the job is a refusal. An outage is not: the run waits for another attempt.
import type { RepoModel } from "./acl.ts";
import { CiClaimRefused, type CiClaimDeps } from "./ci-claim-service.ts";
import type { CiRun } from "./ci-dispatch.ts";
import { CiJobOidcNotConfiguredError } from "./ci-job-oidc.ts";
import type { RunnerTarget } from "./ci-provider.ts";
import { declarationsReadable } from "./ci-reconcile.ts";
import { ForbiddenError } from "./errors.ts";
import { CiRunnerNotConfiguredError } from "./github-ci-config.ts";
import { GitHubReadError } from "./github.ts";
import { UnreadableModelError } from "./model.ts";

/** The workspace's `org_id` and `slug`, and the columns of `workspace_repos` a claim needs. */
export type ClaimRepoRow = {
  org_id: string; slug: string; storage_provider: string; storage_org: string; storage_repo_name: string; repo_slug: string; github_repo: string;
};
/** Every function lets the errors of the database and of GitHub through. Null means missing. */
export type ClaimMainDeps<Repo> = {
  row(run: CiRun): Promise<ClaimRepoRow | null>;
  repo(orgId: string, repoId: string): Promise<Repo | null>;
  reader(repo: Repo): Promise<{ loadHead(): Promise<{ sha: string; model: RepoModel }>; readText(sha: string, path: string): Promise<string> }>;
  /** Where the job would run today, for a provider whose target can change after dispatch. */
  runner?(repo: Repo, run: CiRun): Promise<RunnerTarget>;
  /** The service account registered for this repository under this `sub`. */
  machine(run: CiRun, sub: string): Promise<string | null>;
  gatewayUrl(): string;
};

/**
 * Whether trying again cannot help. GitHub answers 404 for a missing repository, branch or file, 409
 * for an empty repository and 422 for a branch without a commit. Its 401 and 403 also cover expired
 * tokens and rate limits, so they are not proof of anything about the job.
 */
function isRefusal(error: unknown): boolean {
  return error instanceof CiClaimRefused || error instanceof ForbiddenError || error instanceof CiRunnerNotConfiguredError ||
    error instanceof UnreadableModelError || (error instanceof GitHubReadError && [404, 409, 422].includes(error.status));
}

export async function loadClaimMain<Repo>(deps: ClaimMainDeps<Repo>, run: CiRun): ReturnType<CiClaimDeps["loadMain"]> {
  try {
    return await readMain(deps, run);
  } catch (error) {
    throw isRefusal(error) ? new CiClaimRefused() : error;
  }
}

async function readMain<Repo>(deps: ClaimMainDeps<Repo>, run: CiRun): ReturnType<CiClaimDeps["loadMain"]> {
  const row = await deps.row(run);
  const repo = row && await deps.repo(row.org_id, run.repo_id);
  if (!repo) throw new CiClaimRefused();
  if (deps.runner) {
    const current = await deps.runner(repo, run);
    if (current.provider !== run.runner_provider || current.repoName !== run.runner_repo || current.org.toLowerCase() !== run.runner_org.toLowerCase() || current.installationId !== run.runner_installation_id) {
      throw new CiClaimRefused();
    }
  }
  const reader = await deps.reader(repo);
  const { sha, model } = await reader.loadHead();
  // A malformed file reads as if it declared nothing, which can widen rights. The gateway refuses it too.
  if (!declarationsReadable(model)) throw new CiClaimRefused();
  const workflowPath = run.workflow_dir ? `${run.workflow_dir}/.gitfacet/ci.yaml` : ".gitfacet/ci.yaml";
  const workflowText = await reader.readText(sha, workflowPath);
  const service = model.org.directory?.find((entry) => entry.name === run.agent_identity && entry.type === "service");
  const machineId = service?.sub ? await deps.machine(run, service.sub) : null;
  if (!machineId) throw new CiClaimRefused();
  const managed = row.storage_provider === "managed_github";
  return {
    model, workflowText, workflowPath, machineId,
    upstreamRepo: managed ? `${row.storage_org}/${row.storage_repo_name}` : row.github_repo,
    cloneUrl: `${deps.gatewayUrl()}/${managed ? `${row.slug}/${row.repo_slug}` : `${row.slug}/gh/${row.github_repo}`}.git`,
  };
}

/** The answer to a failed claim. With a 503 the run is still queued, and the runner may try again. */
export function claimFailure(error: unknown): { status: number; body: { error: string } } {
  if (error instanceof CiClaimRefused) return { status: 403, body: { error: "claim_refused" } };
  if (error instanceof CiJobOidcNotConfiguredError) {
    console.error("CI job identity unavailable:", error.message);
    return { status: 503, body: { error: "ci_job_oidc_not_configured" } };
  }
  console.error("CI claim unavailable:", error);
  return { status: 503, body: { error: "ci_claim_unavailable" } };
}
