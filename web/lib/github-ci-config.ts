export type CiRunnerMode = "github" | "mock" | "disabled";
export type CiRunnerConfig = {
  mode: CiRunnerMode;
  appId?: string;
  privateKey?: string;
  audience: string;
  mutationConcurrency: number;
  mutationMinIntervalMs: number;
  maxRetries: number;
};

function bounded(env: Record<string, string | undefined>, name: string, fallback: number, min: number, max: number): number {
  const raw = env[name];
  if (raw == null || raw === "") return fallback;
  const value = Number(raw);
  if (!Number.isFinite(value)) throw new Error(`${name} must be a number`);
  return Math.min(max, Math.max(min, Math.trunc(value)));
}

/** Parses the isolated gitfacet-ci GitHub App configuration. */
export function parseCiRunnerConfig(env: Record<string, string | undefined> = process.env): CiRunnerConfig {
  const modeRaw = env["GITHUB_CI_MODE"];
  const mode = (modeRaw || (env["GITHUB_CI_APP_ID"] || env["GITHUB_CI_APP_PRIVATE_KEY"] ? "github" : "disabled")) as CiRunnerMode;
  if (!( ["github", "mock", "disabled"] as string[]).includes(mode)) throw new Error("GITHUB_CI_MODE must be github, mock, or disabled");
  if (mode === "mock" && env.NODE_ENV === "production") throw new Error("mock CI runners are unavailable in production");
  if (mode === "github" && (!env["GITHUB_CI_APP_ID"] || !env["GITHUB_CI_APP_PRIVATE_KEY"])) throw new Error("GitHub CI App credentials are incomplete");
  return {
    mode,
    appId: env["GITHUB_CI_APP_ID"] || undefined,
    privateKey: env["GITHUB_CI_APP_PRIVATE_KEY"] || undefined,
    audience: env.GITHUB_CI_OIDC_AUDIENCE?.trim() || env.GITFACET_CI_OIDC_AUDIENCE?.trim() || "gitfacet-ci",
    mutationConcurrency: bounded(env, "GITHUB_CI_MUTATION_CONCURRENCY", 1, 1, 4),
    mutationMinIntervalMs: bounded(env, "GITHUB_CI_MUTATION_MIN_INTERVAL_MS", 1000, 0, 60000),
    maxRetries: bounded(env, "GITHUB_CI_MAX_RETRIES", 4, 0, 8),
  };
}

export const CI_ORG = /^[a-z0-9](?:[a-z0-9]|-(?=[a-z0-9])){0,38}$/i;

export class CiRunnerNotConfiguredError extends Error {
  constructor(message = "No CI runner configured. Ask a workspace admin to connect a GitHub runner organization or add an external pool in Workspace Settings.") {
    super(message);
    this.name = "CiRunnerNotConfiguredError";
  }
}

export function resolveCiInstallation(
  cfg: CiRunnerConfig,
  workspace?: { org: string | null; installation_id: number | string | null },
) {
  if (cfg.mode === "disabled") throw new CiRunnerNotConfiguredError();
  const org = workspace?.org;
  const installationId = Number(workspace?.installation_id);
  if (!org || !CI_ORG.test(org) || !Number.isSafeInteger(installationId) || installationId <= 0) {
    throw new CiRunnerNotConfiguredError();
  }
  return { org, installationId };
}
