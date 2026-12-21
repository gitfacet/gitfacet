import { forwardedPull, pullResponse } from "@/lib/server/pulls";
export function POST(req: Request) {
  return pullResponse(() => forwardedPull(req));
}
