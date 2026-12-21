import { handleMcpRequest } from "@/lib/mcp";
import { authenticateMcp, callTool, pull } from "@/lib/server/mcp";

export const dynamic = "force-dynamic";

export async function POST(request: Request, { params }: { params: Promise<{ workspace: string }> }) {
  const { workspace } = await params;
  return handleMcpRequest(request, workspace, { authenticate: authenticateMcp, callTool, pull });
}

export const GET = POST;
export const DELETE = POST;
