import {
  compareAndSwapBranch,
  createMultiFileCommit,
  GitHubWriteError,
  loadAclFilesAt,
  seedEmptyRepoFiles,
  tryHeadSha,
  tryRawText,
} from "@/lib/github";
import { PROOF_COOKIE, verifiedLogin } from "@/lib/github-access";
import { ACCOUNT_PROOF_COOKIE } from "@/lib/github-install";
import { InstallationTokenError } from "@/lib/github-app";
import {
  handleBootstrapGet,
  handleBootstrapPost,
  type BootstrapRouteDeps,
} from "@/lib/onboarding-bootstrap";
import {
  currentIdentity,
  currentSession,
  isOrgAdmin,
} from "@/lib/server/session";
import { checkStateSecret, reviewDigest } from "@/lib/github-state";
import { appOrigin, readCookie } from "@/lib/server/http";
import { githubApiUrl, githubWebUrl, requireEnv } from "@/lib/server/env";
import { readTokenForRepo, writeTokenForRepo } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { issuer } from "@/lib/issuer";
import type { RepoRecord } from "@/lib/store";

export const dynamic = "force-dynamic";

// Bootstrap is the sole direct-GitHub write path. It is used only before the repository has a
// canonical `.org/identities.yaml`; all later identities and permissions writes go through the
// authenticated GitFacet gateway.

function routeDeps(): BootstrapRouteDeps<RepoRecord> {
  return {
    appOrigin,
    currentSession,
    isOrgAdmin,
    currentIdentity,
    verifiedAccess(req, target) {
      if (!target.installationId) return null;
      const login = verifiedLogin(
        {
          repo: readCookie(req, PROOF_COOKIE),
          account: readCookie(req, ACCOUNT_PROOF_COOKIE),
        },
        { ...target, installationId: target.installationId },
        {
          secret: checkStateSecret(requireEnv("GITHUB_STATE_SECRET")),
          nowSec: Math.floor(Date.now() / 1000),
        },
      );
      return login ? { login } : null;
    },
    async findOrgRepoById(orgId, id) {
      const repo = await findOrgRepoById(orgId, id);
      return repo?.storageProvider === "managed_github" ? null : repo;
    },
    readToken: (repo) => readTokenForRepo(repo),
    repoToken: (repo) => writeTokenForRepo(repo),
    reviewDigest: (content) =>
      reviewDigest(
        content,
        checkStateSecret(requireEnv("GITHUB_STATE_SECRET")),
      ),
    issuer,
    githubApiUrl,
    githubWebUrl,
    tryHeadSha,
    tryRawText,
    loadAclFilesAt,
    createMultiFileCommit,
    seedEmptyRepoFiles,
    compareAndSwapBranch,
    statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
    isTokenError: (err) => err instanceof InstallationTokenError,
    isNoWriteTokenError: (err) =>
      err instanceof InstallationTokenError && err.failure !== "unavailable",
  };
}

export async function GET(
  req: Request,
  ctx: { params: Promise<{ id: string }> },
) {
  return handleBootstrapGet(req, (await ctx.params).id, routeDeps());
}

export async function POST(
  req: Request,
  ctx: { params: Promise<{ id: string }> },
) {
  return handleBootstrapPost(req, (await ctx.params).id, routeDeps());
}
