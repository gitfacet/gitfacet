import "server-only";
import { createLocalJWKSet, jwtVerify, type JSONWebKeySet } from "jose";
import { authenticateMcpRequest, createServerMcpCaller, type McpTokenBackend } from "@/lib/mcp";
import { fetchFacetBlob } from "@/lib/gateway-facet";
import { auth, issuerUrl } from "./auth";
import { query } from "./db";
import { readerContextCore, type FacetSource } from "./reader";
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
        return typeof payload.sub === "string" && /^user_[A-Za-z0-9]+$/.test(payload.sub) ? { userId: payload.sub } : null;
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

export const callTool = createServerMcpCaller<FacetSource>({
  listWorkspaceRepos: (workspaceId) => store.listWorkspaceRepos(workspaceId),
  loadReaderContext: readerContextCore,
  readBlob: async (source, path) => {
    const blob = await fetchFacetBlob({ ...source, path });
    return Buffer.from(blob.content_base64, "base64").toString("utf8");
  },
});
