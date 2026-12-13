import "server-only";
import { clerkClient } from "@clerk/nextjs/server";
import { authenticateBearer, BlobCache, createToolCaller, enabled, issuer, publicOrigin, protectedResourceUrl, unauthorized, type McpIdentity, type LoadedRepo } from "@/lib/mcp";
import { loadRepo as githubLoadRepo, rawBlobText, rawText, type RepoSource } from "@/lib/github";
import { directoryName, visibilityMap } from "@/lib/acl";
import type { RepoRecord } from "@/lib/store";
import { githubApiUrl } from "./env";
import { tokens } from "./github-token";
import { store } from "./store";
import { workspaceMembership } from "./workspace";

export { enabled, issuer, publicOrigin, protectedResourceUrl, unauthorized, workspaceMembership };
export type { McpIdentity };

export async function authenticateMcp(request: Request, workspaceSlug: string) {
  try {
    const clerk = await clerkClient();
    return await authenticateBearer(request, workspaceSlug, {
    verify: async (req) => {
      const state = await clerk.authenticateRequest(req, { acceptsToken: "oauth_token" });
      if (!state.isAuthenticated || state.tokenType !== "oauth_token") return null;
      const auth = state.toAuth();
      return auth.userId ? { tokenType: state.tokenType, userId: auth.userId } : null;
    },
    membership: (userId, slug) => workspaceMembership(userId, slug),
    emails: async (userId) => {
      const user = await clerk.users.getUser(userId);
      return user.emailAddresses.filter((e) => e.verification?.status === "verified").map((e) => e.emailAddress);
    },
    });
  } catch {
    return unauthorized(request, workspaceSlug);
  }
}

const blobCache = new BlobCache(100);
function sourceFor(record: RepoRecord): RepoSource {
  const [owner, name] = record.githubRepo.split("/");
  return { apiUrl: githubApiUrl(), owner, name, branch: record.defaultBranch, token: "" };
}

const caller = createToolCaller({
  listRepos: (workspace) => store.listWorkspaceRepos(workspace.id),
  async loadRepo(record, identity) {
    const source = sourceFor(record);
    source.token = await tokens().readToken(record);
    const { sha, model } = await githubLoadRepo(source);
    const me = directoryName(model.org, identity.userId, identity.emails);
    return { record, source, sha, model, me, visibility: visibilityMap(model, me ?? "") } satisfies LoadedRepo;
  },
  readFile: async (ctx, entry) => {
    const source = ctx.source as RepoSource;
    return entry.sha ? blobCache.get(entry.sha, () => rawBlobText(source, entry.sha!)) : rawText(source, ctx.sha, entry.path);
  },
});

export const callTool = caller;
