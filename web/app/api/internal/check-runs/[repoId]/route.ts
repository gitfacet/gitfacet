import { producerCheck, pullResponse } from "@/lib/server/pulls";
export async function POST(req: Request, ctx: { params: Promise<{ repoId: string }> }) {
  const { repoId } = await ctx.params;
  return pullResponse(() => producerCheck(req, repoId));
}
