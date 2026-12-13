import "server-only";
import { clerkClient } from "@clerk/nextjs/server";
import { authenticateMcpRequest, createServerMcpCaller } from "@/lib/mcp";
import { rawBlobText, rawText } from "@/lib/github";
import { readerContextCore } from "./reader";
import { store } from "./store";
import { workspaceMembership } from "./workspace";

export async function authenticateMcp(request: Request, workspaceSlug: string) {
  return authenticateMcpRequest(request, workspaceSlug, {
    getClerkClient: clerkClient,
    membership: (userId, slug) => workspaceMembership(userId, slug),
  });
}

export const callTool = createServerMcpCaller({
  listWorkspaceRepos: (workspaceId) => store.listWorkspaceRepos(workspaceId),
  loadReaderContext: readerContextCore,
  rawBlobText,
  rawText,
});
