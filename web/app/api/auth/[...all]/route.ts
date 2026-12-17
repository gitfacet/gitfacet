// Better Auth: sessions, sign-in, organizations, and the OIDC issuer (/api/auth/oauth2/*,
// /api/auth/jwks, /api/auth/.well-known/openid-configuration). Authenticates itself: excluded
// from the session redirect in proxy.ts.
import { toNextJsHandler } from "better-auth/next-js";
import { auth, runAuthPostWithEnrollmentRollback } from "@/lib/server/auth";

export const dynamic = "force-dynamic";

const handler = () => toNextJsHandler(auth());
export const GET = (req: Request) => handler().GET(req);
export const POST = (req: Request) => runAuthPostWithEnrollmentRollback(() => handler().POST(req));
