// POST /api/oauth/token — OAuth 2.0 client credentials grant (RFC 6749 §4.4) for service accounts.
// Body (application/x-www-form-urlencoded): grant_type=client_credentials, optional expires_in (900
// or 3600), and client_id / client_secret unless sent in HTTP Basic. Answers a machine JWT signed by our issuer that
// the gateway accepts as the HTTP Basic password.
//
// Authenticates itself: excluded from the session check in proxy.ts. Returns no repository content. Every
// refusal of the credentials is the same 401 invalid_client; secrets and tokens are never logged.
import { exchangeClientCredentials, parseTokenRequest, type OAuthError } from "@/lib/client-credentials";
import { tooMany } from "@/lib/rate-limit";
import { rateLimits } from "@/lib/server/rate-limit";
import { clientIP } from "@/lib/client-ip";
import { readLimited } from "@/lib/internal-api";
import { machineClient } from "@/lib/server/session";
import { checkServiceAccount } from "@/lib/gateway-facet";
import { gatewayRepoPath } from "@/lib/workspace-paths";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

const MAX_BODY = 4096;
const HEADERS = { "Cache-Control": "no-store", Pragma: "no-cache" };

function oauthError(e: OAuthError) {
  const headers: Record<string, string> = { ...HEADERS };
  if (e.status === 401) headers["WWW-Authenticate"] = 'Basic realm="gitfacet"';
  return Response.json({ error: e.error }, { status: e.status, headers });
}

export async function POST(req: Request) {
  const address = await rateLimits().take("oauth.address", clientIP(req.headers));
  if (!address.allowed) return tooMany(address.retryAfter);
  if (!(req.headers.get("content-type") ?? "").toLowerCase().startsWith("application/x-www-form-urlencoded")) {
    return oauthError({ ok: false, status: 400, error: "invalid_request" });
  }
  const body = await readLimited(req, MAX_BODY);
  if (!body) return oauthError({ ok: false, status: 400, error: "invalid_request" });

  const parsed = parseTokenRequest(req.headers.get("authorization"), new TextDecoder().decode(body));
  if (!parsed.ok) return oauthError(parsed);
  const client = await rateLimits().take("oauth.client", parsed.req.clientId);
  if (!client.allowed) return tooMany(client.retryAfter);

  try {
    const out = await exchangeClientCredentials(
      {
        lookup: (clientId) => store.findClientCredential(clientId),
        serviceAccount: (record, machineId) => {
          if (!record.workspaceSlug) throw new Error("workspace slug is unavailable");
          return checkServiceAccount({ repoPath: gatewayRepoPath(record.workspaceSlug, record.repo), branch: record.repo.defaultBranch, machineId });
        },
        machines: machineClient(),
        touch: (id) => store.touchClientSecret(id),
        revokeAccount: (record) => store.unregisterServiceAccount({ machineId: record.machineId, workspaceId: record.repo.workspaceId, repoId: record.repo.id }),
        log: (fields) => console.info(JSON.stringify(fields)),
      },
      parsed.req,
    );
    if (!out.ok) return oauthError(out);
    return Response.json({ access_token: out.accessToken, token_type: "Bearer", expires_in: out.expiresIn }, { headers: HEADERS });
  } catch {
    console.error('{"event":"oauth.token_unavailable"}');
    return oauthError({ ok: false, status: 503, error: "temporarily_unavailable" });
  }
}
