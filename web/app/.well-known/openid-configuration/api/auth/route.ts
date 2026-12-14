// OpenID discovery for the issuer <app>/api/auth at its path-inserted well-known URL. The standard
// location, <issuer>/.well-known/openid-configuration, is served by the Better Auth handler.
import { oauthProviderOpenIdConfigMetadata } from "@better-auth/oauth-provider";
import { auth } from "@/lib/server/auth";

export const dynamic = "force-dynamic";

export const GET = (req: Request) => oauthProviderOpenIdConfigMetadata(auth())(req);
