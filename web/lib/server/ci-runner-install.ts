import "server-only";
import { createGitHubClient } from "@/lib/github-app";
import { checkStateSecret } from "@/lib/github-state";
import { verifyCiInstallation, type CiInstallation } from "@/lib/ci-runner-settings";
import { ciRunnerBindings } from "./ci-runner-bindings";
import { ciRunnerConfig } from "./ci-runners";
import { query } from "./db";
import { githubApiUrl, githubWebUrl, requireEnv } from "./env";

export function ciInstallDeps() {
  const config = ciRunnerConfig();
  if (config.mode !== "github") throw new Error("GitHub CI is disabled");
  const github = {
    apiUrl: githubApiUrl(), webUrl: githubWebUrl(), fetch,
    clientId: requireEnv("GITHUB_CI_APP_CLIENT_ID"),
    clientSecret: requireEnv("GITHUB_CI_APP_CLIENT_SECRET"),
  };
  return {
    stateSecret: checkStateSecret(process.env.GITHUB_STATE_SECRET),
    webUrl: github.webUrl,
    appSlug: requireEnv("GITHUB_CI_APP_SLUG"),
    nowSec: () => Math.floor(Date.now() / 1000),
    github: createGitHubClient(github),
    verify: (value: CiInstallation, accountId: number) => verifyCiInstallation(value, config, github, accountId),
    save: (orgId: string, value: CiInstallation) => ciRunnerBindings({ query }).save(orgId, value, null),
  };
}
