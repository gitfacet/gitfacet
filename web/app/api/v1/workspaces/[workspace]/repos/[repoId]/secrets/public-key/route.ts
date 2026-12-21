import { contextForSecret, fail, noStore, OPAQUE, ciRunnerClient } from "@/lib/server/ci-secrets";
import { recordCiRunnerRepo } from "@/lib/server/ci-runners";
export const dynamic = "force-dynamic";
export async function GET(req: Request, ctx: { params: Promise<{ workspace: string; repoId: string }> }) {
  const { repoId } = await ctx.params;
  const folder = new URL(req.url).searchParams.get("folder");
  const c = await contextForSecret(req, repoId, folder);
  if (!c) return noStore(OPAQUE, 404);
  try { await ciRunnerClient().provisionRunner(c.target); await recordCiRunnerRepo(c.repo.id, c.target); return noStore(await ciRunnerClient().publicKey(c.target)); }
  catch { return fail(503, "unavailable", "CI secret service unavailable"); }
}
