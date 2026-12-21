import { pullHttp, pullResponse } from "@/lib/server/pulls";
import { checkOrigin } from "@/lib/org";
import { appUrl } from "@/lib/server/auth";

export async function GET(
  req: Request,
  ctx: { params: Promise<{ workspace: string; repoId: string; parts?: string[] }> },
) {
  const { workspace, repoId, parts } = await ctx.params;
  return pullResponse(() => pullHttp(req, workspace, repoId, parts));
}
export async function POST(
  req: Request,
  ctx: { params: Promise<{ workspace: string; repoId: string; parts?: string[] }> },
) {
  if (!checkOrigin(req.headers.get("origin"), appUrl())) {
    return Response.json({ error: "forbidden" }, { status: 403 });
  }
  return GET(req, ctx);
}
