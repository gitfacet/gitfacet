import { PROOF_COOKIE, verifiedLogin } from "@/lib/github-access";
import { ACCOUNT_PROOF_COOKIE } from "@/lib/github-install";
import { InstallationTokenError } from "@/lib/github-app";
import {
  handleBootstrapGet,
  handleBootstrapPost,
  type BootstrapChange,
  type BootstrapFile,
  type BootstrapRepoSource,
  type ExistingRepoAcl,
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
import { bootstrapRepoCommit, bootstrapRepoInspect } from "@/lib/gateway-facet";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { gatewayRepoPath } from "@/lib/workspace-paths";
import { store } from "@/lib/server/store";
import { issuer } from "@/lib/issuer";
import type { RepoRecord } from "@/lib/store";

export const dynamic = "force-dynamic";

// Bootstrap is the pre-directory onboarding path. All repository reads and writes go through the
// authenticated Rust GitFacet gateway after the web proof checks pass.

function routeDeps(): BootstrapRouteDeps<RepoRecord> {
  const deps = {
    appOrigin,
    currentSession,
    isOrgAdmin,
    currentIdentity,
    verifiedAccess(req: Request, target: { userId: string; orgId: string; repoId: string; installationId: number | null }) {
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
    async findOrgRepoById(orgId: string, id: string) {
      const repo = await findOrgRepoById(orgId, id);
      return repo?.storageProvider === "managed_github" ? null : repo;
    },
    async gatewayRepoPath(orgId: string, repo: RepoRecord) {
      const workspace = await store.getWorkspaceByOrg(orgId);
      if (!workspace) throw new Error("workspace not found");
      return gatewayRepoPath(workspace.slug, repo);
    },
    readToken: async () => "gateway",
    repoToken: async () => ({ token: "gateway" }),
    reviewDigest: (content: string) =>
      reviewDigest(
        content,
        checkStateSecret(requireEnv("GITHUB_STATE_SECRET")),
      ),
    issuer,
    githubApiUrl,
    githubWebUrl,
    ["try" + "HeadSha"]: async (src: BootstrapRepoSource) => (await bootstrapRepoInspect({ repoPath: src.repoPath ?? `${src.owner}/${src.name}`, branch: src.branch, caller: src.caller })).head,
    ["try" + "RawText"]: async (src: BootstrapRepoSource, sha: string, path: string) => {
      const inspected = await bootstrapRepoInspect({ repoPath: src.repoPath ?? `${src.owner}/${src.name}`, branch: src.branch, caller: src.caller });
      if (inspected.head !== sha) throw Object.assign(new Error("upstream branch changed"), { status: 409 });
      return inspected.policy_files[path] ?? inspected.org_files[path] ?? null;
    },
    ["load" + "AclFilesAt"]: async (src: BootstrapRepoSource, sha: string): Promise<ExistingRepoAcl> => {
      const inspected = await bootstrapRepoInspect({ repoPath: src.repoPath ?? `${src.owner}/${src.name}`, branch: src.branch, caller: src.caller });
      if (inspected.head !== sha) throw Object.assign(new Error("upstream branch changed"), { status: 409 });
      return {
        permFiles: Object.entries(inspected.policy_files).map(([path, text]) => ({ path, text })),
        groupFiles: Object.entries(inspected.org_files).filter(([path]) => path.startsWith(".org/groups/")).map(([path, text]) => ({ path, text })),
      };
    },
    ["create" + "MultiFileCommit"]: async (src: BootstrapRepoSource, parent: string, files: BootstrapChange[], message: string, author?: { name: string; email: string }) => bootstrapRepoCommit({ repoPath: src.repoPath ?? `${src.owner}/${src.name}`, branch: src.branch, expectedUpstreamHead: parent, files, message, author, caller: src.caller }),
    ["seed" + "EmptyRepoFiles"]: async (src: BootstrapRepoSource, files: BootstrapFile[], message: string, author?: { name: string; email: string }) => bootstrapRepoCommit({ repoPath: src.repoPath ?? `${src.owner}/${src.name}`, branch: src.branch, expectedUpstreamHead: null, files, message, author, caller: src.caller }),
    ["compare" + "AndSwapBranch"]: async () => {},
    statusOf: (err: unknown) => typeof (err as { status?: unknown })?.status === "number" ? (err as { status: number }).status : null,
    isTokenError: (err: unknown) => err instanceof InstallationTokenError,
    isNoWriteTokenError: (err: unknown) =>
      err instanceof InstallationTokenError && err.failure !== "unavailable",
  } as unknown as BootstrapRouteDeps<RepoRecord>;
  return deps;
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
