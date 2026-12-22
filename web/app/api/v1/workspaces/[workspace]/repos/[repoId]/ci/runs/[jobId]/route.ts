import { currentIdentity, currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { readableRepo } from "@/lib/server/repo-write";
import { directoryName } from "@/lib/acl";
import { getCiRun, CiRunNotFound } from "@/lib/ci-runs-service";
import { expireTimedOutCiRuns, getRun } from "@/lib/server/ci-db";

export async function GET(_req: Request, { params }: { params: Promise<{ workspace: string; repoId: string; jobId: string }> }) {
  const [session, identity] = await Promise.all([currentSession(), currentIdentity()]);
  const { workspace: slug, repoId: id, jobId } = await params;
  const ws = session?.orgId ? await store.getWorkspaceBySlug(slug).catch(() => null) : null;
  const repoRecord = ws && session?.orgId === ws.orgId ? (await findOrgManagedRepo(ws.orgId, id)) : null;
  const found = ws && identity && session?.orgId === ws.orgId ? await readableRepo(ws.orgId, repoRecord?.id ?? id, identity) : null;
  const headers = { "Cache-Control": "private, no-store" };
  if (!session?.orgId || !identity || !ws || !found || found instanceof Response || found.repo.workspaceId !== ws.id) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers });
  try { await expireTimedOutCiRuns(found.repo.id); const head = await found.deps.loadHead(); const caller = directoryName(head.model.org, identity.sub, identity.emails, identity.iss); if (!caller) throw new CiRunNotFound(); return Response.json(await getCiRun({ loadMain: async () => head.model, list: async () => [], get: (j) => getRun(found.repo.id, j), logs: async () => new Uint8Array() }, caller, jobId), { headers }); } catch (e) { if (e instanceof CiRunNotFound) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers }); throw e; }
}
