import { handleSyncTarget } from "@/lib/facet-sync-api";
import { syncApi } from "@/lib/server/facet-sync-api";

export const dynamic = "force-dynamic";

export async function DELETE(req: Request, ctx: { params: Promise<{ id: string; targetId: string }> }) {
  return handleSyncTarget(req, "delete", await ctx.params, syncApi);
}
