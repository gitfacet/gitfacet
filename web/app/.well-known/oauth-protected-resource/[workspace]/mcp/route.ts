import { enabled, issuer } from "@/lib/server/mcp";

export async function GET(request: Request, { params }: { params: Promise<{ workspace: string }> }) {
  if (!enabled()) return new Response(null, { status: 404 });
  const { workspace } = await params;
  if (!/^[a-z0-9][a-z0-9-]{0,62}$/i.test(workspace)) return new Response(null, { status: 404 });
  const origin = new URL(request.url).origin;
  return Response.json({ resource: `${origin}/${workspace}/mcp`, authorization_servers: [issuer()], bearer_methods_supported: ["header"] });
}
