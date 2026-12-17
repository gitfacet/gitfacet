import "server-only";
import type { AccessDeps } from "@/lib/github-access";
import type { ClaimDeps } from "@/lib/github-install";
import { checkStateSecret } from "@/lib/github-state";
import { getOrg, isOrgAdmin } from "./session";
import { githubWebUrl, requireEnv } from "./env";
import { githubClient, syncInstallation, tokens } from "./github-token";
import { appOrigin } from "./http";
import { findOrgRepoById } from "./repo-access";
import { store } from "./store";

export function installDeps(req: Request): ClaimDeps {
  const stateSecret = checkStateSecret(requireEnv("GITHUB_STATE_SECRET"));
  return {
    store,
    github: githubClient(),
    isOrgAdmin: isOrgAdmin,
    getOrg: getOrg,
    syncInstallation,
    stateSecret,
    appSlug: requireEnv("GITHUB_APP_SLUG"),
    clientId: requireEnv("GITHUB_APP_CLIENT_ID"),
    appUrl: appOrigin(req),
    webUrl: githubWebUrl(),
    nowSec: () => Math.floor(Date.now() / 1000),
    getAppInstallation: (id) => githubClient().getInstallation(tokens().appJwt(), id),
  };
}

export function accessDeps(req: Request): AccessDeps {
  return {
    github: githubClient(),
    isOrgAdmin,
    findRepo: async (orgId, id) => { const r = await findOrgRepoById(orgId, id); return r && r.storageProvider !== "managed_github" && r.githubRepoId != null ? { id: r.id, githubRepo: r.githubRepo, githubRepoId: r.githubRepoId, defaultBranch: r.defaultBranch, enabled: r.enabled } : null; },
    stateSecret: checkStateSecret(requireEnv("GITHUB_STATE_SECRET")),
    clientId: requireEnv("GITHUB_APP_CLIENT_ID"),
    webUrl: githubWebUrl(),
    appUrl: appOrigin(req),
    nowSec: () => Math.floor(Date.now() / 1000),
  };
}
