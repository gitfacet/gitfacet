import { currentIdentity, currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { findOrgManagedRepo } from "@/lib/server/repo-access";
import { readableRepo } from "@/lib/server/repo-write";
import { directoryName } from "@/lib/acl";
import { listCiRuns } from "@/lib/ci-runs-service";
import { expireTimedOutCiRuns, listRuns } from "@/lib/server/ci-db";

export async function GET(req: Request, { params }: { params: Promise<{ workspace: string; repoId: string }> }) {
  const [session, identity] = await Promise.all([currentSession(), currentIdentity()]);
  const { workspace: slug, repoId: id } = await params;
  const ws = session?.orgId ? await store.getWorkspaceBySlug(slug).catch(() => null) : null;
  let target: Awaited<ReturnType<typeof readableRepo>> | null = null;
  if (ws && identity && session?.orgId === ws.orgId) {
    target = await readableRepo(ws.orgId, id, identity);
    if (target instanceof Response) {
      const managed = await findOrgManagedRepo(ws.orgId, id);
      target = managed ? await readableRepo(ws.orgId, managed.id, identity) : null;
    }
  }
  const headers = { "Cache-Control": "private, no-store" };
  const sha = new URL(req.url).searchParams.get("sha");
  if (!session?.orgId || !identity || !ws || ws.orgId !== session.orgId || !sha || !/^[0-9a-f]{40}$/.test(sha) || !target || target instanceof Response || target.repo.workspaceId !== ws.id) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers });
  await expireTimedOutCiRuns(target.repo.id);
  const head = await target.deps.loadHead();
  const caller = directoryName(head.model.org, identity.sub, identity.emails, identity.iss);
  if (!caller) return Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers });
  return Response.json(await listCiRuns({ loadMain: async () => head.model, list: (s) => listRuns(target.repo.id, s), get: async () => null, logs: async () => new Uint8Array() }, caller, sha), { headers });
}
