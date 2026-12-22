import { pullHttp, pullResponse } from "@/lib/server/pulls";

export async function GET(
  req: Request,
  ctx: { params: Promise<{ workspace: string; repoId: string; parts?: string[] }> },
) {
  const { workspace, repoId, parts } = await ctx.params;
  return pullResponse(() => pullHttp(req, workspace, repoId, parts));
}
export const POST = GET;
export const PATCH = GET;
export const DELETE = GET;
