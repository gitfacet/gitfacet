// GET /api/org/repos/[id]/pdf?path=…[&branch=…] — a PDF of the repository, for the reader's viewer.
// The caller's own rights on the path are resolved by the gateway before the file is read; "View as"
// can only narrow them. A file they can't read gets the same answer as a missing one.
import { pdfNotFound, pdfResponse, pdfUnavailable } from "@/lib/reader-pdf";
import { readBytes, readerContextCore, readerView } from "@/lib/server/reader";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { currentIdentity, currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { repoPublicId } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

export async function GET(req: Request, { params }: { params: Promise<{ id: string }> }) {
  const { id } = await params;
  const query = new URL(req.url).searchParams;
  const session = await currentSession();
  const caller = await currentIdentity();
  if (!session?.orgId || !caller) return pdfNotFound();
  try {
    const repo = await findOrgRepoById(session.orgId, id);
    const workspace = await store.getWorkspaceByOrg(session.orgId);
    if (!repo || !workspace || !repo.enabled || (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return pdfNotFound();
    const load = (branch?: string) => readerContextCore(caller, workspace.slug, repoPublicId(workspace.slug, repo), { workspace, record: repo }, branch);
    const own = await load(query.get("branch") ?? undefined);
    if (own.kind === "error") return pdfUnavailable();
    if (own.kind !== "ok") return pdfNotFound();
    const { ctx } = await readerView(own, () => load());
    return await pdfResponse(ctx, query.get("path") ?? "", readBytes);
  } catch {
    console.error("reader: pdf: unavailable");
    return pdfUnavailable();
  }
}
