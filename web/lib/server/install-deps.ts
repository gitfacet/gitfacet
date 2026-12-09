import "server-only";
import type { ClaimDeps } from "@/lib/github-install";
import { checkStateSecret } from "@/lib/github-state";
import { getOrg, isOrgAdmin } from "./clerk";
import { githubWebUrl, requireEnv } from "./env";
import { githubClient, syncInstallation, tokens } from "./github-token";
import { store } from "./store";

export function installDeps(): ClaimDeps {
  const stateSecret = checkStateSecret(requireEnv("GITHUB_STATE_SECRET"));
  return {
    store,
    github: githubClient(),
    isClerkOrgAdmin: isOrgAdmin,
    getClerkOrg: getOrg,
    syncInstallation,
    stateSecret,
    appSlug: requireEnv("GITHUB_APP_SLUG"),
    webUrl: githubWebUrl(),
    nowSec: () => Math.floor(Date.now() / 1000),
    getAppInstallation: (id) => githubClient().getInstallation(tokens().appJwt(), id),
  };
}
