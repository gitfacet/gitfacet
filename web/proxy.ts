import { NextResponse, type NextRequest } from "next/server";
import { getSessionCookie } from "better-auth/cookies";
import { isGitInfoRefsPath } from "@/lib/git-info-refs-redirect";

// Fail closed (SEC-24.1): every page and route needs a session, except sign-in, sign-up, request
// access (invite-only beta) and the public pages: marketing (/home, /product/*, /manifesto, /pricing), documentation, and the entry point (/),
// which sends signed-out visitors to /home and signed-in users to their workspace (app/page.tsx).
// The cookie check here is optimistic (it only sees that a session cookie exists); every page and
// route still checks the session on the server (lib/server/session.ts), which is authoritative.
const PUBLIC = [
  /^\/$/,
  /^\/home$/,
  /^\/product\/.+/,
  /^\/manifesto$/,
  /^\/pricing$/,
  /^\/sign-in(?:\/.*)?$/,
  /^\/sign-up(?:\/.*)?$/,
  /^\/request-access$/,
  /^\/api\/forms$/,
  /^\/docs(?:\/.*)?$/,
  /^\/guides(?:\/.*)?$/,
  /^\/llms\.txt$/,
  /^\/install\.sh$/,
  /^\/skill\.md$/,
  /^\/\.well-known\/skills\/index\.json$/,
  /^\/\.well-known\/skills\/gitfacet\/SKILL\.md$/,
  /^\/\.well-known\/agent-skills\/index\.json$/,
];

// The first Git request must be able to receive a redirect before any session check. The handler
// validates every segment and returns 404 for invalid shapes, so this exact path exception does
// not expose repository pages or API routes. Git follows the initial redirect and sends auth and
// packfile POSTs only to the gateway origin.
export default function proxy(req: NextRequest) {
  const path = req.nextUrl.pathname;
  if (PUBLIC.some((r) => r.test(path)) || isGitInfoRefsPath(path)) return NextResponse.next();
  if (getSessionCookie(req, { cookiePrefix: "gitfacet" })) return NextResponse.next();
  if (path.startsWith("/api/")) return NextResponse.json({ error: "unauthenticated" }, { status: 401 });
  const signIn = new URL("/sign-in", req.url);
  signIn.searchParams.set("redirect_url", `${path}${req.nextUrl.search}`);
  return NextResponse.redirect(signIn);
}

// The middleware runs on every path except:
// - _next/: Next.js internals (static chunks, image optimizer); no route can start with "_".
// - the files that exist under public/ (none today), each listed exactly (a folder prefix such
//   as "logos/" would also skip a workspace whose slug is "logos"); proxy-matcher.test.ts checks
//   this list against public/;
// - api/internal: shared secret with the gateway (INTERNAL_API_SECRET);
// - api/github/webhook: GitHub HMAC signature;
// - api/health: public, Railway and gateway health check;
// - api/oauth/token: OAuth client credentials grant, authenticated by the client secret;
// - api/v1/runner/{register,poll,claim}: registration token, then Ed25519 request signatures;
// - api/v1/{auth,admin,workspaces,workspaces/<slug>,invitations}: control-plane API of gfct. Bearer
//   token only, cookies ignored (lib/api-v1-auth.ts). Each path is listed exactly;
// - api/v1/workspaces/<slug>/runner-pools, /<pool>, /<pool>/tokens and /<pool>/runners/<runner>: same
//   API, same rule;
// - api/v1/workspaces/<slug>/{members,members/<id>,invitations,invitations/<id>,repos,repos/<id>,
//   repos/<id>/pull-protection}: same;
// - api/v1/workspaces/<slug>/{webhooks,webhooks/<id>,webhooks/<id>/deliveries,audit-log} and
//   api/v1/workspaces/<slug>/repos/<id>/service-accounts/<name>/secrets: same. The browser routes
//   next to them, api/v1/workspaces/<slug>/repos/<id>/{ci,pulls,secrets,tags}, keep their session check;
// - api/oidc/ci/.well-known: public metadata and keys of the CI job identity issuer;
// - api/auth: Better Auth (sign-in, OAuth issuer), which authenticates every call itself;
// - .well-known/{oauth-authorization-server,openid-configuration}/api/auth: public issuer metadata;
// - .well-known/oauth-protected-resource/<workspace>/mcp and /<workspace>/mcp:
//   MCP OAuth discovery (RFC 9728) and bearer-authenticated MCP connector (self-authenticating).
//   Reserved app/platform top-level segments (from RESERVED_WORKSPACE_SLUGS) are excluded so
//   paths like /api/mcp or /settings/mcp never bypass the session check.
// Never exclude by file extension: reader URLs (/<workspace>/gh/<owner>/<repo>/read/<path>) and
// repository names (next.js) end in ".js", ".png", ".csv"... and must go through the session check.
export const config = {
  matcher: ["/((?!_next/|api/internal(?:/|$)|api/github/webhook(?:/|$)|api/health(?:/|$)|api/oauth/token(?:/|$)|api/v1/runner/(?:register|poll|claim)$|api/v1/auth/(?:me|otp/(?:start|verify))$|api/v1/admin/(?:workspaces|enrollments(?:/[A-Za-z0-9_-]+(?:/resend)?)?)$|api/v1/workspaces(?:/[A-Za-z0-9_-]+)?$|api/v1/workspaces/[A-Za-z0-9_-]+/runner-pools(?:/[A-Za-z0-9_-]+(?:/tokens|/runners/[A-Za-z0-9_-]+)?)?$|api/v1/workspaces/[A-Za-z0-9_-]+/(?:webhooks(?:/[A-Za-z0-9_-]+(?:/deliveries)?)?|audit-log|repos/[A-Za-z0-9_-]+/service-accounts/[A-Za-z0-9._-]+/secrets)$|api/v1/workspaces/[A-Za-z0-9_-]+/(?:(?:members|invitations)(?:/[A-Za-z0-9_-]+)?|repos(?:/[A-Za-z0-9_-]+(?:/pull-protection)?)?)$|api/v1/invitations(?:/[A-Za-z0-9_-]+/(?:accept|reject))?$|api/oidc/ci/\\.well-known/(?:openid-configuration|jwks\\.json)$|api/auth(?:/|$)|\\.well-known/(?:oauth-authorization-server|openid-configuration)/api/auth$|\\.well-known/oauth-protected-resource/(?!(?:home|docs|guides|team|onboarding|connect|repos|sign-in|sign-up|sso-callback|llms-txt|request-access|enroll|accept-invitation|oauth|device|brand|settings|integrations|new|gh|favicon-ico|robots-txt|sitemap-xml|product|security|compare|manifesto|pricing|customers|about|blog|company|legal|privacy|terms|solutions|changelog|api|healthz|ready|well-known|admin|login|static|git|www|next)/)[A-Za-z0-9][A-Za-z0-9-]{0,62}/mcp/?$|(?!(?:home|docs|guides|team|onboarding|connect|repos|sign-in|sign-up|sso-callback|llms-txt|request-access|enroll|accept-invitation|oauth|device|brand|settings|integrations|new|gh|favicon-ico|robots-txt|sitemap-xml|product|security|compare|manifesto|pricing|customers|about|blog|company|legal|privacy|terms|solutions|changelog|api|healthz|ready|well-known|admin|login|static|git|www|next)/)[A-Za-z0-9][A-Za-z0-9-]{0,62}/mcp/?$).*)"],
};
