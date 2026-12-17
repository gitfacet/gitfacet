import { managedGitInfoRefsRedirect, methodNotAllowed } from "@/lib/git-info-refs-redirect";

export const dynamic = "force-dynamic";

type Context = { params: Promise<{ workspace?: string; repo?: string }> };

export async function GET(request: Request, context: Context) {
  return managedGitInfoRefsRedirect(request, await context.params);
}

export function POST() {
  return methodNotAllowed();
}

export function HEAD() {
  return methodNotAllowed();
}
