// The OIDC issuer: the web app's Better Auth base path, <APP_URL>/api/auth (lib/server/auth.ts).
// Written into `.org/identities.yaml` (`iss`) and announced to MCP clients (RFC 9728).

export function issuer(env: NodeJS.ProcessEnv = process.env): string {
  const raw = (env.BETTER_AUTH_URL || env.APP_URL || "").trim().replace(/\/+$/, "");
  if (!/^https?:\/\/[A-Za-z0-9.-]+(?::\d+)?$/.test(raw)) return "";
  return `${raw}/api/auth`;
}
