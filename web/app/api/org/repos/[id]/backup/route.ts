// /api/org/repos/[id]/backup, admin only: PUT chooses the GitHub repository that receives a copy
// of main, POST asks for another check, DELETE stops the backup.
import { backupSettings } from "@/lib/backup-settings";
import { backupSettingsDeps } from "@/lib/server/backup-settings";
import { jsonNoStore } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

async function handle(req: Request, ctx: { params: Promise<{ id: string }> }) {
  try {
    const r = await backupSettings(req, (await ctx.params).id, backupSettingsDeps(req, await currentSession()));
    return jsonNoStore(r.body, r.status);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export { handle as PUT, handle as POST, handle as DELETE };
