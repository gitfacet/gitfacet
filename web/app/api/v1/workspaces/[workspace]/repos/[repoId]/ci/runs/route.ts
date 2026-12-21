import { currentIdentity } from "@/lib/server/session";
import { workspaceMembership } from "@/lib/server/workspace";
import { buildModel } from "@/lib/model";
import { listCiRuns } from "@/lib/ci-runs-service";
import { listRuns } from "@/lib/server/ci-db";
export async function GET(req: Request, { params }: { params: Promise<{ workspace: string; repoId: string }> }) {
  const identity = await currentIdentity(); const { workspace, repoId } = await params; const member = identity && await workspaceMembership(identity.sub, workspace); const sha = new URL(req.url).searchParams.get("sha");
  const headers = { "Cache-Control": "private, no-store" };
  if (!identity || !member || !sha || !/^[0-9a-f]{40}$/.test(sha)) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers });
  const model = await buildModel([], async () => "");
  const deps = { loadMain: async () => model, list: (s: string) => listRuns(repoId, s), get: async () => null, logs: async () => new Uint8Array() };
  return Response.json(await listCiRuns(deps, identity.sub, sha), { headers });
}
