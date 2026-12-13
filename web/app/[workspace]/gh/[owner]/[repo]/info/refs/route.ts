import { gitInfoRefsRedirect, methodNotAllowed } from "@/lib/git-info-refs-redirect";

export const dynamic = "force-dynamic";

type Context = { params: Promise<{ workspace: string; owner: string; repo: string }> };

export async function GET(request: Request, { params }: Context) {
  if (request.method !== "GET") return methodNotAllowed();
  return gitInfoRefsRedirect(request, await params);
}

// Git only uses GET for the reference advertisement. Keep all other methods off this public route.
export function HEAD() {
  return methodNotAllowed();
}

export function POST() {
  return methodNotAllowed();
}

export function PUT() {
  return methodNotAllowed();
}

export function PATCH() {
  return methodNotAllowed();
}

export function DELETE() {
  return methodNotAllowed();
}

export function OPTIONS() {
  return methodNotAllowed();
}
