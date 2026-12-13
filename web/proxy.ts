import { clerkMiddleware, createRouteMatcher } from "@clerk/nextjs/server";
import { isGitInfoRefsPath } from "@/lib/git-info-refs-redirect";

// Fail closed (SEC-24.1): every page and route goes through Clerk and requires a session,
// except sign-in, sign-up, SSO callback, and public documentation routes.
// Also public: the marketing pages (/home, /product/*, /manifesto) and the entry point (/), which sends signed-out visitors to
// /home and signed-in users to their workspace (app/page.tsx).
const isPublic = createRouteMatcher(["/", "/home", "/product/(.*)", "/manifesto", "/sign-in(.*)", "/sign-up(.*)", "/sso-callback(.*)", "/docs(.*)", "/llms.txt"]);

// The first Git request must be able to receive a redirect before Clerk sees it. The handler
// validates every segment and returns 404 for invalid shapes, so this exact path exception does
// not expose repository pages or API routes. Git follows the initial redirect and sends auth and
// packfile POSTs only to the gateway origin.
const isGitInfoRefs = (req: Parameters<typeof isPublic>[0]) => isGitInfoRefsPath(req.nextUrl.pathname);

export default clerkMiddleware(async (auth, req) => {
  if (!isPublic(req) && !isGitInfoRefs(req)) await auth.protect();
});

// The middleware runs on every path except:
// - _next/: Next.js internals (static chunks, image optimizer); no route can start with "_".
// - the files that exist under public/ (none today), each listed exactly (a folder prefix such
//   as "logos/" would also skip a workspace whose slug is "logos"); proxy-matcher.test.ts checks
//   this list against public/;
// - api/internal: shared secret with the gateway (INTERNAL_API_SECRET);
// - api/github/webhook: GitHub HMAC signature;
// - api/health: public, Railway and gateway health check;
// - .well-known/oauth-protected-resource/<workspace>/mcp and /<workspace>/mcp:
//   MCP OAuth discovery (RFC 9728) and bearer-authenticated MCP connector (self-authenticating).
//   Reserved app/platform top-level segments (from RESERVED_WORKSPACE_SLUGS) are excluded so
//   paths like /api/mcp or /settings/mcp never bypass Clerk.
// Never exclude by file extension: reader URLs (/<workspace>/gh/<owner>/<repo>/read/<path>) and
// repository names (next.js) end in ".js", ".png", ".csv"... and must go through Clerk.
export const config = {
  matcher: ["/((?!_next/|api/internal(?:/|$)|api/github/webhook(?:/|$)|api/health(?:/|$)|\\.well-known/oauth-protected-resource/(?!(?:api|home|docs|team|onboarding|connect|repos|sign-in|sign-up|sso-callback|llms-txt|brand|settings|new|gh|favicon-ico|robots-txt|sitemap-xml|product|security|compare|manifesto|pricing|customers|about|blog|company|legal|privacy|terms|solutions|changelog|healthz|ready|well-known|admin|login|static|git|www|next)/)[A-Za-z0-9][A-Za-z0-9-]{0,62}/mcp/?$|(?!(?:api|home|docs|team|onboarding|connect|repos|sign-in|sign-up|sso-callback|llms-txt|brand|settings|new|gh|favicon-ico|robots-txt|sitemap-xml|product|security|compare|manifesto|pricing|customers|about|blog|company|legal|privacy|terms|solutions|changelog|healthz|ready|well-known|admin|login|static|git|www|next)/)[A-Za-z0-9][A-Za-z0-9-]{0,62}/mcp/?$).*)"],
};
