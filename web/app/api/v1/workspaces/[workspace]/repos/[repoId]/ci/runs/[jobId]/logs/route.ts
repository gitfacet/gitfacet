import { currentIdentity } from "@/lib/server/session";
import { workspaceMembership } from "@/lib/server/workspace";
import { buildModel } from "@/lib/model";
import { getCiRunLogs, CiRunNotFound } from "@/lib/ci-runs-service";
import { getRun } from "@/lib/server/ci-db";
import { ciRunnerClient } from "@/lib/server/ci-runners";
export async function GET(_req: Request, { params }: { params: Promise<{ workspace: string; repoId: string; jobId: string }> }) {
  const identity = await currentIdentity(); const { workspace, repoId, jobId } = await params; const member = identity && await workspaceMembership(identity.sub, workspace); const headers = { "Cache-Control": "private, no-store" };
  if (!identity || !member) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers });
  try { const model = await buildModel([], async () => ""); const bytes = await getCiRunLogs({ loadMain: async () => model, list: async () => [], get: (j) => getRun(repoId, j), logs: async (run) => ciRunnerClient().fetchRunLogs({ org: run.runner_org, repoName: run.runner_repo, installationId: run.runner_installation_id }, run.github_run_id!) }, identity.sub, jobId); return new Response(Buffer.from(bytes), { headers: { ...headers, "Content-Type": "application/zip" } }); } catch (e) { if (e instanceof CiRunNotFound) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers }); throw e; }
}
