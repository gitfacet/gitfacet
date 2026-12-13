import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { WebStandardStreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/webStandardStreamableHttp.js";
import { z } from "zod";
import { authenticateMcp, callTool } from "@/lib/server/mcp";
import { enabled, MCP_TOOL_ANNOTATIONS, MCP_TOOL_DESCRIPTIONS } from "@/lib/mcp";
import type { WorkspaceRow } from "@/lib/store";

const common = { repo: z.string().optional() };

function server(workspace: { workspace: WorkspaceRow }, identity: { userId: string; emails: string[] }) {
  const mcp = new McpServer({ name: "GitFacet", version: "1.0.0" });
  // The callbacks intentionally re-check repository state on each call. The route is stateless.
  mcp.registerTool("whoami", { description: MCP_TOOL_DESCRIPTIONS.whoami, annotations: MCP_TOOL_ANNOTATIONS }, async () => ({ ...(await callTool("whoami", {}, workspace!.workspace, identity)) }));
  mcp.registerTool("list_files", { description: MCP_TOOL_DESCRIPTIONS.list_files, inputSchema: { ...common, path: z.string().optional(), depth: z.number().optional() }, annotations: MCP_TOOL_ANNOTATIONS }, async (args) => callTool("list_files", args, workspace!.workspace, identity));
  mcp.registerTool("read_file", { description: MCP_TOOL_DESCRIPTIONS.read_file, inputSchema: { ...common, path: z.string().optional(), start_line: z.number().optional(), max_lines: z.number().optional() }, annotations: MCP_TOOL_ANNOTATIONS }, async (args) => callTool("read_file", args, workspace!.workspace, identity));
  mcp.registerTool("search", { description: MCP_TOOL_DESCRIPTIONS.search, inputSchema: { ...common, query: z.string().optional(), path: z.string().optional(), regex: z.boolean().optional() }, annotations: MCP_TOOL_ANNOTATIONS }, async (args) => callTool("search", args, workspace!.workspace, identity));
  mcp.registerTool("explain_access", { description: MCP_TOOL_DESCRIPTIONS.explain_access, inputSchema: { ...common, path: z.string().optional() }, annotations: MCP_TOOL_ANNOTATIONS }, async (args) => callTool("explain_access", args, workspace!.workspace, identity));
  return mcp;
}

export async function POST(request: Request, { params }: { params: Promise<{ workspace: string }> }) {
  if (!enabled()) return new Response(null, { status: 404 });
  const { workspace: slug } = await params;
  const access = await authenticateMcp(request, slug);
  if (access instanceof Response) return access;
  const mcp = server(access, access.identity);
  const transport = new WebStandardStreamableHTTPServerTransport({ sessionIdGenerator: undefined, enableJsonResponse: true });
  await mcp.connect(transport);
  return transport.handleRequest(request);
}

export const GET = POST;
export const DELETE = POST;
