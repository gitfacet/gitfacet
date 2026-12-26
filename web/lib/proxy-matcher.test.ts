import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, relative, sep } from "node:path";
import { RESERVED_WORKSPACE_SLUGS } from "./workspace-paths.ts";

// The session middleware's matcher (proxy.ts), compiled by Next.js's own function, exactly as the
// build does. proxy.ts is read as text: Next.js reads `config` statically, so the matcher is a
// literal, and importing proxy.ts would load Better Auth.
const web = join(import.meta.dirname, "..");
const source = readFileSync(join(web, "proxy.ts"), "utf8");
const literal = source.match(/matcher:\s*\[([\s\S]*?)\]\s*,?\s*\}/)?.[1];
assert.ok(literal, "matcher array not found in proxy.ts");
const sources = [...literal.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => JSON.parse(`"${m[1]}"`) as string);
const require = createRequire(join(web, "package.json"));
const { getMiddlewareMatchers } = require("next/dist/build/analysis/get-page-static-info.js") as {
  getMiddlewareMatchers: (m: string[], config: object) => { regexp: string }[];
};
const matchers = getMiddlewareMatchers(sources, {}).map((m) => new RegExp(m.regexp));
const runs = (pathname: string) => matchers.some((r) => r.test(pathname));

test("reader URLs that look like static files go through the middleware", () => {
  for (const ext of ["js", "mjs", "css", "png", "jpg", "svg", "ico", "json", "csv", "html", "txt", "md", "zip", "woff2", "webmanifest"]) {
    for (const p of [`/acme/gh/o/r/read/src/file.${ext}`, `/acme/gh/o/r/read/file.${ext}`, `/logos/gh/o/r/read/ditto.${ext}`]) {
      assert.ok(runs(p), p);
    }
  }
  // Repository names may contain dots (next.js, socket.io).
  for (const p of ["/acme/gh/vercel/next.js", "/acme/gh/vercel/next.js/read", "/acme/gh/vercel/next.js/read/docs/a.md", "/acme/gh/o/logo.png"]) {
    assert.ok(runs(p), p);
  }
});

test("guides are public only under their reserved path segment", () => {
  const pattern = source.split("\n").map((line) => line.trim()).find((line) => line.startsWith("/^\\/guides"));
  assert.ok(pattern);
  const publicGuide = new RegExp(pattern.slice(1, pattern.lastIndexOf("/")));
  for (const path of ["/guides", "/guides/", "/guides/from-scratch"]) {
    assert.ok(runs(path) && publicGuide.test(path), path);
  }
  for (const path of ["/guides-team", "/guides2/handbook", "/acme/guides"]) {
    assert.ok(runs(path) && !publicGuide.test(path), path);
  }
});

test("pages and API routes go through the middleware", () => {
  for (const p of ["/", "/acme", "/acme/settings", "/onboarding", "/api/org/repos", "/api/org/repos/x.json", "/api/org/repos/1/permissions",
    "/api/github/install", "/api/healthz", "/api/internalx", "/api/oauth", "/api/oauth/tokens", "/api/oauth/authorize", "/api/authx", "/api/v1/runner", "/api/v1/runner/other", "/api/v1/runner/poll/x", "/api/v1/runnerx/poll", "/api/v1", "/api/v1/auth", "/api/v1/auth/me/x", "/api/v1/admin", "/api/v1/admin/enrollments/id/other", "/api/v1/admin/pending-users/x", "/api/v1/admin/pending-usersx", "/api/v1/workspacesx", "/api/v1/workspaces/acme/other", "/api/v1/workspaces/acme/membersx", "/api/v1/workspaces/acme/members/id/x", "/api/v1/workspaces/acme/invitations/id/x", "/api/v1/workspaces/acme/reposx",
    "/api/v1/workspaces/acme/repos/id/ci", "/api/v1/workspaces/acme/repos/id/ci/runs", "/api/v1/workspaces/acme/repos/id/ci/runs/1/logs", "/api/v1/workspaces/acme/repos/id/pulls", "/api/v1/workspaces/acme/repos/id/pulls/1", "/api/v1/workspaces/acme/repos/id/secrets", "/api/v1/workspaces/acme/repos/id/secrets/public-key", "/api/v1/workspaces/acme/repos/id/tags",
    "/api/v1/workspaces/acme/repos/id/other", "/api/v1/workspaces/acme/repos/id/pull-protectionx", "/api/v1/workspaces/acme/repos/id/pull-protection/x", "/api/v1/workspaces/acme/repos/pull-protection/pulls", "/api/v1/invitations/id", "/api/oidc/ci", "/api/oidc/ci/.well-known/other", "/.well-known/openid-configuration/api/authx", "/api/github/webhooks", "/logos", "/logos/ditto.svg", "/logos/other.svg", "/logos/ditto.svg/x", "/_next"]) {
    assert.ok(runs(p), p);
  }
});

test("only Next.js internals, real public files and self-authenticated routes skip it", () => {
  for (const p of ["/_next/static/chunks/chunk.js", "/_next/static/css/app.css", "/_next/image", "/api/internal/repo-token", "/api/github/webhook", "/api/health", "/api/oauth/token", "/api/v1/runner/register", "/api/v1/runner/poll", "/api/v1/runner/claim", "/api/v1/auth/me", "/api/v1/admin/enrollments/a_B-1/resend", "/api/v1/admin/pending-users", "/api/v1/workspaces", "/api/v1/workspaces/acme", "/api/v1/workspaces/acme/members", "/api/v1/workspaces/acme/members/user_1", "/api/v1/workspaces/acme/invitations", "/api/v1/workspaces/acme/invitations/a1", "/api/v1/workspaces/acme/repos", "/api/v1/workspaces/acme/repos/00000000-0000-4000-8000-000000000001", "/api/v1/workspaces/acme/repos/00000000-0000-4000-8000-000000000001/pull-protection", "/api/v1/invitations/a1/accept", "/api/oidc/ci/.well-known/openid-configuration", "/api/oidc/ci/.well-known/jwks.json", "/api/auth/sign-in/email", "/api/auth/oauth2/token", "/api/auth/jwks",
    "/.well-known/oauth-authorization-server/api/auth", "/.well-known/openid-configuration/api/auth",
    "/.well-known/oauth-protected-resource/acme/mcp", "/.well-known/oauth-protected-resource/a-2/mcp/",
    "/.well-known/oauth-protected-resource/Acme/mcp", "/.well-known/oauth-protected-resource/Acme/mcp/",
    "/acme/mcp", "/a-2/mcp/", "/Acme/mcp", "/Acme/mcp/"]) {
    assert.ok(!runs(p), p);
  }
  for (const p of ["/.well-known/oauth-protected-resource/acme/mcp/other", "/acme/mcp/other", "/Acme/mcp/other", "/acme/mcp-other", "/acme/gh/o/r/read/x", "/acme/mcp/other/x"]) assert.ok(runs(p), p);
});

test("only the exact runner pool routes of the control-plane API skip it", () => {
  const pools = "/api/v1/workspaces/acme/runner-pools", id = "0b9f6c1e-3f52-4c55-9d0e-2f7f7b0f3a11";
  for (const p of [pools, `${pools}/${id}`, `${pools}/${id}/tokens`, `${pools}/${id}/runners/${id}`, "/api/v1/workspaces/handle-available/runner-pools", "/api/v1/workspaces/a_B-1/runner-pools"]) {
    assert.ok(!runs(p), p);
  }
  for (const p of [`${pools}x`, `${pools}.json`, `${pools}/${id}/x`, `${pools}/${id}/tokens/x`, `${pools}/${id}/tokensx`, `${pools}/${id}/runners`, `${pools}/${id}/runners/${id}/x`,
    `${pools}/${id}/runner/${id}`, `${pools}/a.b`, `${pools}/a%2Fb`, "/api/v1/workspaces/acme/runner-pool", "/api/v1/workspaces/acme/x/runner-pools", "/api/v1/workspaces/acme/repos/id/runner-pools",
    "/api/v1/workspaces/acme/repos/id/secrets", "/api/v1/workspaces/acme/repos/id/ci/runs", "/api/v1/runner-pools", "/api/org/workspace/runner-pools", `/api/org/workspace/runner-pools/${id}/tokens`,
    "/x/api/v1/workspaces/acme/runner-pools", "/acme/runner-pools"]) {
    assert.ok(runs(p), p);
  }
});

test("under a workspace, only the bearer-only control-plane paths skip it", () => {
  const ws = "/api/v1/workspaces/acme";
  const repo = `${ws}/repos/0b7c4f0e-1111-4222-8333-444455556666`;
  for (const p of [`${ws}/webhooks`, `${ws}/webhooks/w-1`, `${ws}/webhooks/w-1/deliveries`, `${ws}/audit-log`, repo, `${repo}/service-accounts/agent-ci.v2_x/secrets`]) {
    assert.ok(!runs(p), p);
  }
  for (const p of [
    // The browser routes of a repository.
    `${repo}/ci/runs`, `${repo}/ci/runs/j1`, `${repo}/ci/runs/j1/logs`, `${repo}/pulls`, `${repo}/pulls/1/merge`, `${repo}/secrets`, `${repo}/secrets/public-key`, `${repo}/tags`,
    // Beside, above and below the paths that skip it.
    `${ws}/webhooksx`, `${ws}/webhooks/w-1/x`, `${ws}/webhooks/w-1/deliveriesx`, `${ws}/webhooks/w-1/deliveries/d-1`, `${ws}/audit-logx`, `${ws}/audit-log/x`,
    `${repo}/webhooks`, `${repo}/audit-log`, `${repo}/service-accounts`, `${repo}/service-accounts/secrets`, `${repo}/service-accounts/agent-ci`, `${repo}/service-accounts/agent-ci/tokens`,
    `${repo}/service-accounts/agent-ci/secretsx`, `${repo}/service-accounts/agent-ci/secrets/x`, `${repo}/service-accounts/a/b/secrets`, `${repo}/service-accounts/a%2Fb/secrets`,
    `${repo}/pulls/service-accounts/agent-ci/secrets`, `${ws}/service-accounts/agent-ci/secrets`, "/api/v1/workspaces/a/b/webhooks", "/api/v1/webhooks", "/api/v1/audit-log",
    "/api/org/workspace/webhooks", "/api/org/workspace/audit-log", "/api/org/repos/1/identities/agent-ci/secrets",
  ]) {
    assert.ok(runs(p), p);
  }
});

test("every file under public/ is excluded, and nothing else is", () => {
  const files: string[] = [];
  const walk = (dir: string) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.isDirectory()) walk(join(dir, e.name));
      else files.push("/" + relative(join(web, "public"), join(dir, e.name)).split("\\").join("/"));
    }
  };
  // public/ has no file today (git keeps no empty folder): then the matcher lists none.
  if (existsSync(join(web, "public"))) walk(join(web, "public"));
  for (const f of files) assert.ok(!runs(f), `${f} exists under public/ but the middleware runs on it`);
  const listed = [...source.matchAll(/\|([a-z0-9/_-]+(?:\\\\\.[a-z0-9]+)+)\$/gi)].map((m) => "/" + m[1].replaceAll("\\\\", ""));
  assert.deepEqual(listed.sort(), files.sort(), "matcher's public files differ from public/");
});

test("repository pages, sign-in redirect included, are never cacheable (next.config.ts headers)", async () => {
  const { default: nextConfig } = (await import("../next.config.ts")) as { default: { headers: () => Promise<{ source: string; headers: { key: string; value: string }[] }[]> } };
  const { tryToParsePath } = require("next/dist/lib/try-to-parse-path.js") as { tryToParsePath: (s: string) => { regexStr?: string } };
  const rules = (await nextConfig.headers()).filter((r) => r.headers.some((h) => h.key === "Cache-Control" && /\bprivate\b/.test(h.value) && /\bno-store\b/.test(h.value)));
  const covered = (p: string) => rules.some((r) => new RegExp(tryToParsePath(r.source).regexStr!).test(p));
  for (const p of ["/acme/gh/o/r", "/acme/gh/vercel/next.js", "/acme/gh/o/r/read", "/acme/gh/o/r/read/src/app.js", "/acme/gh/o/r/read/docs/logo.png", "/acme/gh/o/r/read/a.csv"]) {
    assert.ok(covered(p), p);
  }
});

test("reserved app and platform segments never bypass the session check on /<slug>/mcp", () => {
  for (const slug of RESERVED_WORKSPACE_SLUGS) {
    assert.ok(runs(`/${slug}/mcp`), `/${slug}/mcp must run through the session check`);
    assert.ok(runs(`/${slug}/mcp/`), `/${slug}/mcp/ must run through the session check`);
    assert.ok(runs(`/.well-known/oauth-protected-resource/${slug}/mcp`), `/.well-known/oauth-protected-resource/${slug}/mcp must run through the session check`);
  }
});

test("every page and route handler under app/ runs through the session check except the explicit self-authenticated list", () => {
  const selfAuthRoutes = new Set([
    "app/api/internal/repo-token/route.ts",
    "app/api/internal/pulls/route.ts",
    "app/api/internal/secrets/route.ts",
    "app/api/internal/check-runs/[repoId]/route.ts",
    "app/api/internal/ci/reconcile/route.ts",
    "app/api/internal/ci/branch-pushers/route.ts",
    "app/api/internal/ci/dispatch/route.ts",
    "app/api/internal/ci/claim/route.ts",
    "app/api/internal/ci/callback/route.ts",
    "app/api/v1/runner/register/route.ts",
    "app/api/v1/runner/poll/route.ts",
    "app/api/v1/runner/claim/route.ts",
    "app/api/v1/auth/otp/start/route.ts",
    "app/api/v1/auth/otp/verify/route.ts",
    "app/api/v1/auth/me/route.ts",
    "app/api/v1/admin/enrollments/route.ts",
    "app/api/v1/admin/enrollments/[id]/route.ts",
    "app/api/v1/admin/enrollments/[id]/resend/route.ts",
    "app/api/v1/admin/pending-users/route.ts",
    "app/api/v1/admin/workspaces/route.ts",
    "app/api/v1/workspaces/route.ts",
    "app/api/v1/workspaces/[workspace]/route.ts",
    "app/api/v1/workspaces/[workspace]/runner-pools/route.ts",
    "app/api/v1/workspaces/[workspace]/runner-pools/[poolId]/route.ts",
    "app/api/v1/workspaces/[workspace]/runner-pools/[poolId]/tokens/route.ts",
    "app/api/v1/workspaces/[workspace]/runner-pools/[poolId]/runners/[runnerId]/route.ts",
    "app/api/v1/workspaces/handle-available/route.ts",
    "app/api/v1/workspaces/[workspace]/webhooks/route.ts",
    "app/api/v1/workspaces/[workspace]/webhooks/[id]/route.ts",
    "app/api/v1/workspaces/[workspace]/webhooks/[id]/deliveries/route.ts",
    "app/api/v1/workspaces/[workspace]/audit-log/route.ts",
    "app/api/v1/workspaces/[workspace]/repos/[repoId]/service-accounts/[name]/secrets/route.ts",
    "app/api/v1/workspaces/[workspace]/members/route.ts",
    "app/api/v1/workspaces/[workspace]/members/[userId]/route.ts",
    "app/api/v1/workspaces/[workspace]/invitations/route.ts",
    "app/api/v1/workspaces/[workspace]/invitations/[id]/route.ts",
    "app/api/v1/workspaces/[workspace]/repos/route.ts",
    "app/api/v1/workspaces/[workspace]/repos/[repoId]/route.ts",
    "app/api/v1/workspaces/[workspace]/repos/[repoId]/pull-protection/route.ts",
    "app/api/v1/invitations/route.ts",
    "app/api/v1/invitations/[id]/accept/route.ts",
    "app/api/v1/invitations/[id]/reject/route.ts",
    "app/api/oidc/ci/.well-known/openid-configuration/route.ts",
    "app/api/oidc/ci/.well-known/jwks.json/route.ts",
    "app/api/github/webhook/route.ts",
    "app/api/health/route.ts",
    "app/api/oauth/token/route.ts",
    "app/api/auth/[...all]/route.ts",
    "app/.well-known/oauth-authorization-server/api/auth/route.ts",
    "app/.well-known/openid-configuration/api/auth/route.ts",
    "app/.well-known/oauth-protected-resource/[workspace]/mcp/route.ts",
    "app/[workspace]/mcp/route.ts",
  ]);
  const found: { file: string; sample: string }[] = [];
  const walkApp = (dir: string) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, e.name);
      if (e.isDirectory()) walkApp(full);
      else if (/^(page|route)\.(tsx?|jsx?|mjs)$/.test(e.name)) {
        const segments = relative(join(web, "app"), dir).split(sep).filter(Boolean);
        const parts: string[] = [];
        for (const s of segments) {
          if (/^\(.*\)$/.test(s) || s.startsWith("@")) continue;
          if (/^\[\[?\.\.\..+\]?\]$/.test(s)) parts.push("a/b");
          else if (s === "[workspace]") parts.push("acme");
          else if (/^\[.+\]$/.test(s)) parts.push("sample");
          else parts.push(s);
        }
        found.push({ file: relative(web, full).split(sep).join("/"), sample: `/${parts.join("/")}` });
      }
    }
  };
  walkApp(join(web, "app"));
  assert.ok(found.length > 20, `only ${found.length} routes found under app/`);
  for (const r of found) {
    if (selfAuthRoutes.has(r.file)) {
      assert.ok(!runs(r.sample), `${r.file} (${r.sample}) is allowlisted as self-authenticated but runs the session check`);
    } else {
      assert.ok(runs(r.sample), `${r.file} (${r.sample}) unexpectedly skips the session check`);
    }
  }
});
