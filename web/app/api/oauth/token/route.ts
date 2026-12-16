// POST /api/oauth/token — OAuth 2.0 client credentials grant (RFC 6749 §4.4) for service accounts.
// Body (application/x-www-form-urlencoded): grant_type=client_credentials, optional expires_in (900
// or 3600), and client_id / client_secret unless sent in HTTP Basic. Answers a machine JWT signed by our issuer that
// the gateway accepts as the HTTP Basic password.
//
// Authenticates itself: excluded from the session check in proxy.ts. Returns no repository content. Every
// refusal of the credentials is the same 401 invalid_client; secrets and tokens are never logged.
import { exchangeClientCredentials, parseTokenRequest, type OAuthError } from "@/lib/client-credentials";
import { RateLimiter } from "@/lib/rate-limit";
import { machineClient } from "@/lib/server/session";
import { readDepsFor } from "@/lib/server/repo-write";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

const MAX_BODY = 4096;
// gfct asks for a token about once an hour per job; these leave room for retries and many jobs.
const perClient = new RateLimiter(30, 60_000);
const perAddress = new RateLimiter(120, 60_000);

const HEADERS = { "Cache-Control": "no-store", Pragma: "no-cache" };

function oauthError(e: OAuthError) {
  const headers: Record<string, string> = { ...HEADERS };
  if (e.status === 401) headers["WWW-Authenticate"] = 'Basic realm="gitfacet"';
  return Response.json({ error: e.error }, { status: e.status, headers });
}

const tooMany = () => Response.json({ error: "slow_down" }, { status: 429, headers: { ...HEADERS, "Retry-After": "60" } });

export async function POST(req: Request) {
  const address = req.headers.get("x-forwarded-for")?.split(",")[0]?.trim() || "unknown";
  if (!perAddress.take(address)) return tooMany();
  if (!(req.headers.get("content-type") ?? "").toLowerCase().startsWith("application/x-www-form-urlencoded")) {
    return oauthError({ ok: false, status: 400, error: "invalid_request" });
  }
  const body = await req.text();
  if (body.length > MAX_BODY) return oauthError({ ok: false, status: 400, error: "invalid_request" });

  const parsed = parseTokenRequest(req.headers.get("authorization"), body);
  if (!parsed.ok) return oauthError(parsed);
  if (!perClient.take(parsed.req.clientId)) return tooMany();

  try {
    const out = await exchangeClientCredentials(
      {
        lookup: (clientId) => store.findClientCredential(clientId),
        repoDeps: readDepsFor,
        machines: machineClient(),
        touch: (id) => store.touchClientSecret(id),
        revokeAccount: (record) => store.unregisterServiceAccount({ machineId: record.machineId, workspaceId: record.repo.workspaceId, repoId: record.repo.id }),
        log: (fields) => console.info(JSON.stringify(fields)),
      },
      parsed.req,
    );
    if (!out.ok) return oauthError(out);
    return Response.json({ access_token: out.accessToken, token_type: "Bearer", expires_in: out.expiresIn }, { headers: HEADERS });
  } catch (err) {
    console.error("oauth token:", (err as Error).message);
    return oauthError({ ok: false, status: 503, error: "temporarily_unavailable" });
  }
}
