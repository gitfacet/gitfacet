import type { NextConfig } from "next";

// Clerk Frontend API origin, decoded from the publishable key (pk_<env>_<base64("<host>$")>).
// Baked in at build time, like the key itself.
function clerkFrontendApi(): string[] {
  const key = process.env.NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY ?? "";
  const m = key.match(/^pk_(?:test|live)_([A-Za-z0-9+/=_-]+)$/);
  if (!m) return [];
  try {
    const host = Buffer.from(m[1], "base64").toString("utf8").replace(/\$$/, "");
    return /^[a-z0-9.-]+$/i.test(host) ? [`https://${host}`] : [];
  } catch {
    return [];
  }
}

const clerk = [...clerkFrontendApi(), "https://*.clerk.accounts.dev", "https://*.clerk.com"];
const dev = process.env.NODE_ENV !== "production";

// Clerk-compatible Content-Security-Policy (scripts and requests to the Frontend API, images,
// Cloudflare bot challenge in a frame, blob: workers).
const csp = [
  "default-src 'self'",
  `script-src 'self' 'unsafe-inline'${dev ? " 'unsafe-eval'" : ""} ${clerk.join(" ")} https://challenges.cloudflare.com`,
  `connect-src 'self' ${clerk.join(" ")} https://clerk-telemetry.com https://*.clerk-telemetry.com https://raw.githubusercontent.com`,
  "img-src 'self' data: https://img.clerk.com https://avatars.githubusercontent.com",
  "style-src 'self' 'unsafe-inline'",
  "font-src 'self' data:",
  "frame-src 'self' https://challenges.cloudflare.com",
  "worker-src 'self' blob:",
  "frame-ancestors 'none'",
  "base-uri 'self'",
  "form-action 'self'",
  "object-src 'none'",
].join("; ");

const PRIVATE_NO_STORE = "private, no-cache, no-store, max-age=0, must-revalidate";

const securityHeaders = [
  { key: "Strict-Transport-Security", value: "max-age=63072000; includeSubDomains" },
  { key: "Content-Security-Policy", value: csp },
  { key: "X-Content-Type-Options", value: "nosniff" },
  { key: "X-Frame-Options", value: "DENY" },
  { key: "Referrer-Policy", value: "no-referrer" },
  { key: "Permissions-Policy", value: "camera=(), microphone=(), geolocation=()" },
];

const nextConfig: NextConfig = {
  // Standalone Docker image (web/Dockerfile): .next/standalone/server.js.
  output: "standalone",
  devIndicators: false,
  poweredByHeader: false,
  async headers() {
    return [
      { source: "/(.*)", headers: securityHeaders },
      // A shared cache (Railway's CDN) must never store a per-person answer: every path is
      // private and no-store except the explicit public list below, which serves the same bytes
      // to everyone and no repository content (Next.js build assets, /llms.txt; a file added to
      // public/ is listed here and in proxy.ts). Reader URLs can end in ".js", ".png"... which a CDN caches by default.
      // lib/cache-policy.test.ts walks every route of app/ and fails on any route left uncovered.
      // Same value Next.js sends on pages rendered on demand, so those answers do not change.
      { source: "/:path((?!_next/static/|llms\\.txt$).*)", headers: [{ key: "Cache-Control", value: PRIVATE_NO_STORE }] },
      { source: "/api/(.*)", headers: [{ key: "Cache-Control", value: "no-store" }] },
    ];
  },
};

export default nextConfig;
