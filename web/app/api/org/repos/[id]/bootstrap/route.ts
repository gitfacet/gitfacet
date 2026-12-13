import { compareAndSwapBranch, createMultiFileCommit, GitHubWriteError, loadAclFilesAt, seedEmptyRepoFiles, tryHeadSha, tryRawText } from "@/lib/github";
import { InstallationTokenError } from "@/lib/github-app";
import { handleBootstrapGet, handleBootstrapPost, type BootstrapRouteDeps } from "@/lib/onboarding-bootstrap";
import { currentIdentity, currentSession, isOrgAdmin } from "@/lib/server/clerk";
import { appOrigin } from "@/lib/server/http";
import { githubApiUrl, githubWebUrl, gatewayUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { issuer } from "@/lib/clerk-issuer";
import type { RepoRecord } from "@/lib/store";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

function routeDeps(): BootstrapRouteDeps<RepoRecord> {
  return {
    appOrigin,
    currentSession,
    isOrgAdmin,
    currentIdentity,
    findOrgRepoById,
    readToken: (repo) => tokens().readToken(repo),
    repoToken: (repo) => tokens().repoToken(repo),
    issuer,
    githubApiUrl,
    githubWebUrl,
    gatewayUrl,
    getWorkspaceSlug: async (orgId) => (await store.getWorkspaceByOrg(orgId))?.slug ?? null,
    tryHeadSha,
    tryRawText,
    loadAclFilesAt,
    createMultiFileCommit,
    seedEmptyRepoFiles,
    compareAndSwapBranch,
    statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
    isTokenError: (err) => err instanceof InstallationTokenError,
    isNoWriteTokenError: (err) => err instanceof InstallationTokenError && err.failure !== "unavailable",
  };
}

export async function GET(req: Request, ctx: { params: Promise<{ id: string }> }) {
  return handleBootstrapGet(req, (await ctx.params).id, routeDeps());
}

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  return handleBootstrapPost(req, (await ctx.params).id, routeDeps());
}
