import { CiRunnerNotConfiguredError, parseCiRunnerConfig, resolveCiInstallation } from "./github-ci-config.ts";
import { parseFlyCiConfig } from "./fly-ci-config.ts";
import { deriveFlyNoSecretApp, deriveFlySecretApp } from "./fly-ci-runners.ts";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, type CiRunnerTarget } from "./ci-runners.ts";

export type CiProvider = "fly" | "mock" | "github_byo" | "pool";
export type RunnerTarget = CiRunnerTarget & { provider: CiProvider; poolId?: string };

export function runnerName(provider: CiProvider, workspace: string, repo: string, folder?: string) {
  if (provider === "github_byo") return folder ? deriveSecretRunnerRepo(workspace, repo, folder) : deriveNoSecretRunnerRepo(workspace, repo);
  return folder ? deriveFlySecretApp(workspace, repo, folder) : deriveFlyNoSecretApp(workspace, repo);
}

/** An external pool, or the placeholder of a job whose labels match none. */
export function poolTarget(poolId?: string): RunnerTarget {
  // The GitHub columns of ci_runs are NOT NULL.
  return { provider: "pool", org: "pool", installationId: 0, repoName: `pool-${poolId ?? "none"}`, ...(poolId ? { poolId } : {}) };
}

export function resolveRunnerTarget(
  workspace: string, repo: string, folder: string,
  binding: { org: string | null; installation_id: number | string | null },
  env: Record<string, string | undefined> = process.env,
): RunnerTarget {
  if (!binding) throw new CiRunnerNotConfiguredError();
  if (binding.org != null || binding.installation_id != null) {
    const target = resolveCiInstallation(parseCiRunnerConfig(env), binding);
    return { ...target, provider: "github_byo", repoName: runnerName("github_byo", workspace, repo, folder) };
  }
  const fly = parseFlyCiConfig(env);
  if (fly.mode === "disabled") throw new CiRunnerNotConfiguredError();
  // Zero cannot be a GitHub installation. The existing column is NOT NULL.
  return { provider: fly.mode, org: fly.org, installationId: 0, repoName: runnerName(fly.mode, workspace, repo, folder) };
}
