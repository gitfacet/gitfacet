import { metadataResponse } from "@/lib/mcp";

export const dynamic = "force-dynamic";

export async function GET(request: Request, { params }: { params: Promise<{ workspace: string }> }) {
  const { workspace } = await params;
  return metadataResponse(request, workspace);
}
