import type { NextConfig } from "next";

const dev = process.env.NODE_ENV !== "production";

// Content-Security-Policy. Sign-in runs on our own origin (Better Auth at /api/auth); avatars come
// from Google and GitHub.
const csp = [
  "default-src 'self'",
  `script-src 'self' 'unsafe-inline'${dev ? " 'unsafe-eval'" : ""}`,
  "connect-src 'self' https://raw.githubusercontent.com",
  "img-src 'self' data: https://lh3.googleusercontent.com https://avatars.githubusercontent.com",
  "style-src 'self' 'unsafe-inline'",
  "font-src 'self' data:",
  "frame-src 'self'",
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
  // A second dev server in the same folder needs its own build directory (NEXT_DIST_DIR=.next-x).
  ...(process.env.NEXT_DIST_DIR ? { distDir: process.env.NEXT_DIST_DIR } : {}),
  // PDF.js: the data files its route serves (app/api/pdfjs), and never its Node-only canvas, a
  // native binary the server does not use (PDFs are drawn in the browser).
  // Next.js looks for these patterns anywhere in a route, so "/*" covers nested routes too.
  outputFileTracingIncludes: { "/api/pdfjs/[[]kind[]]/[[]file[]]": ["./node_modules/pdfjs-dist/{cmaps,standard_fonts,wasm}/*"] },
  outputFileTracingExcludes: { "/*": ["./node_modules/@napi-rs/**"] },
  devIndicators: false,
  poweredByHeader: false,
  async headers() {
    return [
      { source: "/(.*)", headers: securityHeaders },
      // A shared cache (Railway's CDN) must never store a per-person answer: every path is
      // private and no-store except the explicit public list below, which serves the same bytes
      // to everyone and no repository content (Next.js build assets, /llms.txt, /install.sh, and
      // the static Agent Skill endpoints; a file added to public/ is listed here and in proxy.ts).
      // Reader URLs can end in ".js", ".png"... which a CDN caches by default.
      // lib/cache-policy.test.ts walks every route of app/ and fails on any route left uncovered.
      // Same value Next.js sends on pages rendered on demand, so those answers do not change.
      {
        source:
          "/:path((?!_next/static/|llms\\.txt$|install\\.sh$|skill\\.md$|\\.well-known/skills/index\\.json$|\\.well-known/skills/gitfacet/SKILL\\.md$|\\.well-known/agent-skills/index\\.json$).*)",
        headers: [{ key: "Cache-Control", value: PRIVATE_NO_STORE }],
      },
      { source: "/api/(.*)", headers: [{ key: "Cache-Control", value: "no-store" }] },
    ];
  },
};

export default nextConfig;
