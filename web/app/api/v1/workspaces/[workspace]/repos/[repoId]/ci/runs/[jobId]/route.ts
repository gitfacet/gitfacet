import { currentIdentity } from "@/lib/server/session";
import { workspaceMembership } from "@/lib/server/workspace";
import { buildModel } from "@/lib/model";
import { getCiRun, CiRunNotFound } from "@/lib/ci-runs-service";
import { getRun } from "@/lib/server/ci-db";
export async function GET(_req: Request, { params }: { params: Promise<{ workspace: string; repoId: string; jobId: string }> }) {
  const identity = await currentIdentity(); const { workspace, repoId, jobId } = await params; const member = identity && await workspaceMembership(identity.sub, workspace); const headers = { "Cache-Control": "private, no-store" };
  if (!identity || !member) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers });
  try { const model = await buildModel([], async () => ""); return Response.json(await getCiRun({ loadMain: async () => model, list: async () => [], get: (j) => getRun(repoId, j), logs: async () => new Uint8Array() }, identity.sub, jobId), { headers }); } catch (e) { if (e instanceof CiRunNotFound) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers }); throw e; }
}
