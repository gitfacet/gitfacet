"use client";

// Browser client for Better Auth (lib/server/auth.ts). The OAuth provider client plugin carries the
// signed authorization request through sign-in, so gfct and MCP clients get their redirect back.
import { createAuthClient } from "better-auth/react";
import { emailOTPClient, organizationClient } from "better-auth/client/plugins";
import { oauthDeviceAuthorizationClient, oauthProviderClient } from "@better-auth/oauth-provider/client";

export const authClient = createAuthClient({
  basePath: "/api/auth",
  plugins: [organizationClient(), emailOTPClient(), oauthProviderClient(), oauthDeviceAuthorizationClient()],
});
