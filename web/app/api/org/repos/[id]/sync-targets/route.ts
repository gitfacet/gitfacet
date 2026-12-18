import { handleSyncTarget } from "@/lib/facet-sync-api";
import { syncApi } from "@/lib/server/facet-sync-api";

export const dynamic = "force-dynamic";

export async function GET(req: Request, ctx: { params: Promise<{ id: string }> }) {
  return handleSyncTarget(req, "list", await ctx.params, syncApi);
}

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  return handleSyncTarget(req, "configure", await ctx.params, syncApi);
}
