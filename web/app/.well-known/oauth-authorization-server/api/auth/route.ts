// RFC 8414 metadata for the issuer <app>/api/auth (path-inserted well-known URL), read by MCP clients.
import { oauthProviderAuthServerMetadata } from "@better-auth/oauth-provider";
import { auth } from "@/lib/server/auth";

export const dynamic = "force-dynamic";

export const GET = (req: Request) => oauthProviderAuthServerMetadata(auth())(req);
