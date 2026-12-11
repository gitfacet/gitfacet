import { clerkMiddleware, createRouteMatcher } from "@clerk/nextjs/server";

// Fail closed (SEC-24.1): every page and route goes through Clerk and requires a session,
// except sign-in, sign-up, SSO callback, and public documentation routes.
// Also public: the marketing pages (/home, /product/*, /manifesto) and the entry point (/), which sends signed-out visitors to
// /home and signed-in users to their workspace (app/page.tsx).
const isPublic = createRouteMatcher(["/", "/home", "/product/(.*)", "/manifesto", "/sign-in(.*)", "/sign-up(.*)", "/sso-callback(.*)", "/docs(.*)", "/llms.txt"]);

export default clerkMiddleware(async (auth, req) => {
  if (!isPublic(req)) await auth.protect();
});

// The middleware runs on every path except:
// - _next/: Next.js internals (static chunks, image optimizer); no route can start with "_".
// - the files that exist under public/, each listed exactly (a folder prefix such as "logos/"
//   would also skip a workspace whose slug is "logos"); proxy-matcher.test.ts checks this list
//   against public/;
// - api/internal: shared secret with the gateway (INTERNAL_API_SECRET);
// - api/github/webhook: GitHub HMAC signature;
// - api/health: public, Railway and gateway health check.
// Never exclude by file extension: reader URLs (/<workspace>/gh/<owner>/<repo>/read/<path>) and
// repository names (next.js) end in ".js", ".png", ".csv"... and must go through Clerk.
export const config = {
  matcher: ["/((?!_next/|logos/ditto\\.svg$|api/internal(?:/|$)|api/github/webhook(?:/|$)|api/health(?:/|$)).*)"],
};
