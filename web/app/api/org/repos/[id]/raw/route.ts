// GET /api/org/repos/[id]/raw?sha=<commit>&path=<fichier> — membre : contenu d'un fichier pour l'explorateur.
// Le jeton d'installation reste côté serveur ; le navigateur ne reçoit que le texte.
import { rawText } from "@/lib/github";
import { currentSession } from "@/lib/server/clerk";
import { githubApiUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";

export const dynamic = "force-dynamic";

const text = (body: string, status = 200) =>
  new Response(body, { status, headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store, private" } });

export async function GET(req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  const url = new URL(req.url);
  const sha = url.searchParams.get("sha") ?? "";
  const path = url.searchParams.get("path") ?? "";
  if (!/^[0-9a-f]{40}$/.test(sha) || !path || path.length > 1024 || path.split("/").some((s) => s === "" || s === "." || s === "..")) {
    return text("Requête invalide", 400);
  }
  const session = await currentSession();
  if (!session?.orgId) return text("Introuvable", 404);
  try {
    const repo = await findOrgRepoById(session.orgId, id);
    if (!repo || !repo.enabled) return text("Introuvable", 404);
    const token = await tokens().readToken(repo);
    const [owner, name] = repo.githubRepo.split("/");
    return text(await rawText({ apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token }, sha, path));
  } catch (err) {
    console.error("raw:", (err as Error).message);
    return text("Lecture impossible", 503);
  }
}
