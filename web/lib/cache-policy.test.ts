import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, relative, sep } from "node:path";

// No shared cache (Railway's CDN in front of web/) may store a per-person answer. next.config.ts
// marks every path "private, no-store" except an explicit public list; this test walks every page
// and route handler of app/ and fails on any route whose answers a shared cache could keep.

/**
 * The ONLY paths allowed to be publicly cacheable. Each serves the same bytes to everyone and no
 * repository content. A path here must also be excluded from the catch-all rule of next.config.ts.
 */
const PUBLIC: { path: string; reason: string }[] = [
  { path: "/_next/static/chunks/app.js", reason: "Next.js build assets: immutable, named after their content, the same for everyone" },
  { path: "/llms.txt", reason: "fixed guide for AI assistants (lib/docs/llm-guide), built at compile time, no repository content" },
  { path: "/docs.md", reason: "fixed raw Markdown documentation, built at compile time, no repository content" },
  { path: "/llms-full.txt", reason: "fixed full agent reference, built at compile time, no repository content" },
  { path: "/install.sh", reason: "fixed POSIX installer script for gfct (lib/install-script), built at compile time, no repository content" },
  { path: "/skill.md", reason: "fixed GitFacet Agent Skill markdown (lib/docs/agent-skill), built at compile time, no repository content" },
  { path: "/.well-known/skills/index.json", reason: "fixed well-known Agent Skill discovery index (lib/docs/agent-skill), built at compile time, no repository content" },
  { path: "/.well-known/skills/gitfacet/SKILL.md", reason: "fixed GitFacet Agent Skill markdown for well-known discovery (lib/docs/agent-skill), built at compile time, no repository content" },
  { path: "/.well-known/agent-skills/index.json", reason: "fixed Agent Skills Discovery v0.2.0 manifest (lib/docs/agent-skill), built at compile time, no repository content" },
];

const web = join(import.meta.dirname, "..");
const require = createRequire(join(web, "package.json"));
const { tryToParsePath } = require("next/dist/lib/try-to-parse-path.js") as { tryToParsePath: (s: string) => { regexStr?: string } };
const { default: nextConfig } = (await import("../next.config.ts")) as {
  default: { headers: () => Promise<{ source: string; headers: { key: string; value: string }[] }[]> };
};
const rules = (await nextConfig.headers()).flatMap((r) =>
  r.headers.filter((h) => h.key.toLowerCase() === "cache-control").map((h) => ({ source: r.source, value: h.value, re: new RegExp(tryToParsePath(r.source).regexStr!) })),
);

/** The Cache-Control next.config.ts gives a path: the last matching rule wins, as in Next.js. */
function configured(path: string): { value: string; source: string } | null {
  let hit: { value: string; source: string } | null = null;
  for (const r of rules) if (r.re.test(path)) hit = { value: r.value, source: r.source };
  return hit;
}
const unshareable = (v: string) => /\bno-store\b/.test(v) || /\bprivate\b/.test(v);

type Route = { file: string; samples: string[] };

/** Every page.tsx / route.ts of app/, with sample URLs (dynamic segments filled, dotted names included). */
function routes(): Route[] {
  const out: Route[] = [];
  const walk = (dir: string) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, e.name);
      if (e.isDirectory()) walk(full);
      else if (/^(page|route)\.(tsx?|jsx?|mjs)$/.test(e.name)) {
        const segments = relative(join(web, "app"), dir).split(sep).filter(Boolean);
        let paths = [""];
        for (const s of segments) {
          if (/^\(.*\)$/.test(s) || s.startsWith("@")) continue; // route group, parallel slot: not in the URL
          const values = /^\[\[\.\.\..+\]\]$/.test(s)
            ? ["", "src/app.js", "docs/logo.png", "data/export.csv", "a/b.json"]
            : /^\[\.\.\..+\]$/.test(s)
              ? ["src/app.js", "docs/logo.png", "data/export.csv"]
              : /^\[.+\]$/.test(s)
                ? ["sample", "sample.js", "sample.png"]
                : [s];
          paths = paths.flatMap((p) => values.map((v) => (v ? `${p}/${v}` : p)));
        }
        out.push({ file: relative(web, full), samples: [...new Set(paths.map((p) => p || "/"))] });
      }
    }
  };
  walk(join(web, "app"));
  return out;
}

const isPublic = (path: string) => PUBLIC.some((p) => p.path === path || (p.path.startsWith("/_next/static/") && path.startsWith("/_next/static/")));

test("every page and route handler of app/ is private and no-store, or on the public list", () => {
  const found = routes();
  assert.ok(found.length > 20, `only ${found.length} routes found under app/: is the walk broken?`);
  const problems: string[] = [];
  for (const r of found) {
    const source = readFileSync(join(web, r.file), "utf8");
    for (const path of r.samples) {
      if (isPublic(path)) continue;
      const c = configured(path);
      if (!c || !unshareable(c.value)) {
        problems.push(`${r.file} answers ${path} with Cache-Control ${c ? `"${c.value}" (rule ${c.source})` : "unset"}`);
      }
    }
    // Advisory only: a text scan for a route that asks for a shared cache itself (an explicit public
    // header, a static or revalidated rendering). It misses headers set through new Headers().set()
    // or a constant, static pages, generateStaticParams and opengraph-image routes. The guarantee is
    // the path check above: the catch-all rule of next.config.ts overrides a route's own
    // Cache-Control, so every non-public path answers "private, no-store" whatever the route does.
    const cacheable = /["']Cache-Control["']\s*:\s*["'][^"']*(public|s-maxage|max-age=[1-9])/i.test(source) ||
      /export\s+const\s+(dynamic\s*=\s*["']force-static["']|revalidate\s*=\s*[1-9])/.test(source);
    if (cacheable && !r.samples.every(isPublic)) {
      problems.push(`${r.file} asks for a shared cache (public or s-maxage Cache-Control, force-static or revalidate) on ${r.samples.join(", ")}`);
    }
  }
  assert.deepEqual(problems, [], [
    "A shared cache (Railway's CDN) could store these answers and serve them to another person:",
    ...problems.map((p) => `  - ${p}`),
    "Fix: answer with Cache-Control \"private, no-store\" (the catch-all rule of web/next.config.ts does it unless the path",
    "is excluded there), or, ONLY if the route serves the same bytes to everyone and no repository content, add it to",
    "PUBLIC in web/lib/cache-policy.test.ts with a one-line reason and exclude it from the catch-all rule.",
  ].join("\n"));
});

test("the public list and next.config.ts agree", () => {
  for (const p of PUBLIC) {
    const c = configured(p.path);
    assert.ok(!c || !unshareable(c.value), `${p.path} is on the public list but next.config.ts makes it "${c?.value}": remove it from the list`);
    assert.ok(p.reason.length > 10, `${p.path}: give a reason`);
  }
  // Everything else, including paths no route defines yet, is private and no-store.
  for (const path of ["/", "/home", "/new-route", "/export.csv", "/acme/gh/o/r/read/a.csv", "/api/new", "/_next/image", "/logos/ditto.svg", "/logos/other.svg", "/llms.txt.bak", "/install.sh.bak", "/skill.md.bak", "/.well-known/skills/other/SKILL.md"]) {
    const c = configured(path);
    assert.ok(c && unshareable(c.value), `${path}: ${c?.value ?? "no Cache-Control"}`);
  }
});
