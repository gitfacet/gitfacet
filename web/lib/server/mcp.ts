import "server-only";
import { clerkClient } from "@clerk/nextjs/server";
import { authenticateMcpRequest, BlobCache, createToolCaller, enabled, issuer, publicOrigin, protectedResourceUrl, unauthorized, type McpIdentity, type LoadedRepo } from "@/lib/mcp";
import { rawBlobText, rawText, type RepoSource } from "@/lib/github";
import { visibilityMap } from "@/lib/acl";
import { readerContextCore } from "./reader";
import { store } from "./store";
import { workspaceMembership } from "./workspace";

export { enabled, issuer, publicOrigin, protectedResourceUrl, unauthorized, workspaceMembership };
export type { McpIdentity };

export async function authenticateMcp(request: Request, workspaceSlug: string) {
  return authenticateMcpRequest(request, workspaceSlug, {
    getClerkClient: clerkClient,
    membership: (userId, slug) => workspaceMembership(userId, slug),
  });
}

const blobCache = new BlobCache(100);

const caller = createToolCaller({
  listRepos: (workspace) => store.listWorkspaceRepos(workspace.id),
  async loadRepo(record, identity, workspace) {
    const res = await readerContextCore(
      { sub: identity.userId, emails: identity.emails },
      workspace.slug,
      record.githubRepo.toLowerCase(),
      { workspace: { slug: workspace.slug, name: workspace.name }, record },
    );
    if (res.kind !== "ok") throw new Error(`repo ${res.kind}`);
    return { record: res.record, source: res.source, sha: res.sha, model: res.model, me: res.me, visibility: visibilityMap(res.model, res.me ?? "") } satisfies LoadedRepo;
  },
  readFile: async (ctx, entry) => {
    const source = ctx.source as RepoSource;
    return entry.sha ? blobCache.get(entry.sha, () => rawBlobText(source, entry.sha!)) : rawText(source, ctx.sha, entry.path);
  },
});

export const callTool = caller;
