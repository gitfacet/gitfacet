import "server-only";
import { pullsFor } from "./pulls";
import { PullError } from "@/lib/pull-store";
import type { McpIdentity, McpWorkspace, ToolResult } from "@/lib/mcp";
import { createLocalJWKSet, jwtVerify, type JSONWebKeySet } from "jose";
import { authenticateMcpRequest, createServerMcpCaller, type McpTokenBackend } from "@/lib/mcp";
import { fetchFacetBlob, fetchFacetBranches, fetchFacetTags } from "@/lib/gateway-facet";
import { auth, issuerUrl } from "./auth";
import { query } from "./db";
import { readerContextCore, type FacetSource } from "./reader";
import type { RepoRecord } from "@/lib/store";
import { store } from "./store";
import { workspaceMembership } from "./workspace";

// MCP bearer tokens are JWT access tokens from our own issuer: checked here against its keys (read
// from the database, no HTTP call), for the workspace's MCP resource only.
const tokenBackend = async (): Promise<McpTokenBackend> => {
  const jwks = (await auth().api.getJwks()) as JSONWebKeySet;
  const keys = createLocalJWKSet(jwks);
  return {
    async verifyAccessToken(token, resource) {
      try {
        const { payload } = await jwtVerify(token, keys, { issuer: issuerUrl(), audience: resource, algorithms: ["RS256"] });
        return typeof payload.sub === "string" && /^user_[A-Za-z0-9]+$/.test(payload.sub) ? { userId: payload.sub, pullWrite: typeof payload.scope === "string" && payload.scope.split(" ").includes("pulls:write") } : null;
      } catch {
        return null;
      }
    },
    async verifiedEmails(userId) {
      const { rows } = await query<{ email: string }>(`SELECT email FROM "user" WHERE id = $1 AND "emailVerified"`, [userId]);
      return rows.map((r) => r.email);
    },
  };
};

export async function authenticateMcp(request: Request, workspaceSlug: string) {
  return authenticateMcpRequest(request, workspaceSlug, {
    backend: tokenBackend,
    membership: (userId, slug) => workspaceMembership(userId, slug),
  });
}

const gatewayPath = (record: RepoRecord, workspace: McpWorkspace) =>
  record.storageProvider === "managed_github"
    ? `${workspace.slug}/${record.repoSlug ?? "workspace"}`
    : `${workspace.slug}/gh/${record.githubRepo}`;

export const callTool = createServerMcpCaller<FacetSource>({
  listWorkspaceRepos: (workspaceId) => store.listWorkspaceRepos(workspaceId),
  loadReaderContext: readerContextCore,
  readBlob: async (source, path, expectedFacetCommit) => {
    const blob = await fetchFacetBlob({ ...source, path, expectedFacetCommit });
    return Buffer.from(blob.content_base64, "base64").toString("utf8");
  },
  listTags: (record, identity, workspace) =>
    fetchFacetTags({ repoPath: gatewayPath(record, workspace), caller: { sub: identity.userId, emails: identity.emails, iss: issuerUrl() } }),
  listBranches: async (record, identity, workspace) => {
    const repoPath = gatewayPath(record, workspace);
    try {
      const response = await fetchFacetBranches({ repoPath, caller: { sub: identity.userId, emails: identity.emails, iss: issuerUrl() } });
      return response.status === "ok" && response.branches.some((item) => item.name === record.defaultBranch)
        ? response.branches
        : [{ name: record.defaultBranch, facet_commit: "" }];
    } catch {
      return [{ name: record.defaultBranch, facet_commit: "" }];
    }
  },
});

export async function pull(repo: string, number: number | undefined, command: Record<string, unknown>, workspace: McpWorkspace, identity: McpIdentity): Promise<ToolResult> {
  try {
    if (!identity.pullWrite && !["list", "view", "diff", "comments", "reviews", "checks"].includes(String(command.action))) throw new PullError();
    const run = await pullsFor(workspace.slug, repo, identity.userId, true);
    return { content: [{ type: "text", text: JSON.stringify(await run(number, command)) }] };
  } catch (error) {
    return { isError: true, content: [{ type: "text", text: error instanceof PullError ? error.message : "unavailable" }] };
  }
}
