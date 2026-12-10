import { clerkMiddleware, createRouteMatcher } from "@clerk/nextjs/server";

// Fail closed (SEC-24.1): every page and route goes through Clerk and requires a session,
// except sign-in, sign-up, SSO callback, and public documentation routes.
// Also public: the marketing pages (/home, /product/*, /manifesto, /compare) and the entry point (/), which sends signed-out visitors to
// /home and signed-in users to their workspace (app/page.tsx).
const isPublic = createRouteMatcher(["/", "/home", "/product/(.*)", "/compare", "/manifesto", "/sign-in(.*)", "/sign-up(.*)", "/sso-callback(.*)", "/docs(.*)", "/llms.txt"]);

export default clerkMiddleware(async (auth, req) => {
  if (!isPublic(req)) await auth.protect();
});

// Excluded from Clerk middleware, each with its own authentication:
// - api/internal: shared secret with the gateway (INTERNAL_API_SECRET);
// - api/github/webhook: GitHub HMAC signature;
// - api/health: public, Railway and gateway health check.
// Static assets and _next are excluded as well.
export const config = {
  matcher: [
    "/((?!_next|api/internal|api/github/webhook|api/health|[^?]*\\.(?:html?|css|js(?!on)|jpe?g|webp|png|gif|svg|ttf|woff2?|ico|csv|docx?|xlsx?|zip|webmanifest)).*)",
    "/(api(?!/internal|/github/webhook|/health)|trpc)(.*)",
  ],
};
