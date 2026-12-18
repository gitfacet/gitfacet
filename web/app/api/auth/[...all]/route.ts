// Better Auth: sessions, sign-in, organizations, and the OIDC issuer (/api/auth/oauth2/*,
// /api/auth/jwks, /api/auth/.well-known/openid-configuration). Authenticates itself: excluded
// from the session redirect in proxy.ts.
import { authHeaders } from "@/lib/client-ip";
import { standardRetryAfter } from "@/lib/rate-limit";
import { toNextJsHandler } from "better-auth/next-js";
import { auth, runAuthPostWithEnrollmentRollback } from "@/lib/server/auth";

export const dynamic = "force-dynamic";

async function handle(req: Request, method: "GET" | "POST") {
  const request = new Request(req, { headers: authHeaders(req.headers) });
  const result = await toNextJsHandler(auth())[method](request);
  return standardRetryAfter(result);
}

export const GET = (req: Request) => handle(req, "GET");
export const POST = (req: Request) => runAuthPostWithEnrollmentRollback(() => handle(req, "POST"));
