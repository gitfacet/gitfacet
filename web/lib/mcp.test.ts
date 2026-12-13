import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { buildModel } from "./model.ts";
import { directoryName, visibilityMap, type RepoModel } from "./acl.ts";
import {
  authenticateBearer,
  BlobCache,
  createToolCaller,
  enabled,
  isSafeRegex,
  issuer,
  MCP_TOOL_ANNOTATIONS,
  MCP_TOOL_NAMES,
  metadataResponse,
  publicOrigin,
  workspaceMembership,
  type LoadedRepo,
  type McpIdentity,
} from "./mcp.ts";

const fixture = path.join(import.meta.dirname, "../../server/crates/acl/tests/fixtures/acl-parity");
function walk(dir: string, rel = ""): { path: string; type: "file" | "dir"; size?: number; sha?: string }[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const p = rel ? `${rel}/${entry.name}` : entry.name;
    return entry.isDirectory() ? [{ path: p, type: "dir" as const }, ...walk(path.join(dir, entry.name), p)] : [{ path: p, type: "file" as const }];
  });
}

const identity: McpIdentity = { userId: "user_alice", emails: [] };
const workspace = { id: "ws-1", slug: "acme", name: "Acme" };
const record = { id: "repo-1", workspaceId: "ws-1", installationId: 1, githubRepo: "Acme/Brain", githubRepoId: 1, defaultBranch: "main", private: true, enabled: true };

async function modelFor(user = "alice") {
  const model = await buildModel(walk(fixture), async (p) => fs.readFileSync(path.join(fixture, p), "utf8"));
  return { model, me: user, sha: "a".repeat(40) };
}

function harness(opts: { repos?: typeof record[]; user?: string; extra?: (model: RepoModel) => void; contents?: Record<string, string> } = {}) {
  const fetched: string[] = [];
  const cache = new BlobCache(2);
  const loaded = new Map<string, LoadedRepo>();
  const load = async (r: typeof record, _id: McpIdentity) => {
    let value = loaded.get(r.id);
    if (!value) {
      const built = await modelFor(opts.user ?? "alice");
      opts.extra?.(built.model);
      value = { record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: built.sha, model: built.model, me: built.me, visibility: visibilityMap(built.model, built.me) };
      loaded.set(r.id, value);
    }
    return value;
  };
  const caller = createToolCaller({
    listRepos: async () => opts.repos ?? [record],
    loadRepo: load,
    readFile: async (ctx, entry) => cache.get(entry.sha ?? entry.path, async () => {
      fetched.push(entry.path);
      return opts.contents?.[entry.path] ?? fs.readFileSync(path.join(fixture, entry.path), "utf8");
    }),
    now: () => "2026-01-01T00:00:00.000Z",
    log: (line) => logs.push(line),
  });
  return { caller, fetched };
}

const logs: unknown[] = [];
const json = (result: { content: [{ text: string }] }) => JSON.parse(result.content[0].text) as Record<string, unknown>;

test("feature flag and protected-resource metadata", () => {
  assert.equal(enabled({ MCP_CONNECTOR_ENABLED: "0" }), false);
  assert.equal(enabled({ MCP_CONNECTOR_ENABLED: "true" }), true);
  assert.equal(issuer({ CLERK_DOMAIN: "clerk.example.com" }), "https://clerk.example.com");
  assert.equal(issuer({ NEXT_PUBLIC_CLERK_FRONTEND_API: "https://clerk.example.com/" }), "https://clerk.example.com");
  process.env.APP_URL = "https://app.gitfacet.test/";
  const response = metadataResponse(new Request("http://0.0.0.0/.well-known/oauth-protected-resource/acme/mcp"), "acme", { MCP_CONNECTOR_ENABLED: "1", APP_URL: process.env.APP_URL, CLERK_ISSUER: "https://clerk.test" });
  assert.equal(response.status, 200);
  return response.json().then((body) => {
    assert.deepEqual(body, { resource: "https://app.gitfacet.test/acme/mcp", authorization_servers: ["https://clerk.test"], bearer_methods_supported: ["header"] });
    assert.equal(publicOrigin(new Request("https://public.test/x"), {}), "https://public.test");
    assert.equal(metadataResponse(new Request("https://public.test/x"), "acme", { MCP_CONNECTOR_ENABLED: "1" }).status, 503);
  });
});

test("membership returns the same null for non-member, unknown, and invalid slugs", async () => {
  const deps = { getWorkspaceBySlug: async (slug: string) => slug === "acme" ? { ...workspace, clerkOrgId: "org_acme" } : null, listUserOrgIds: async () => ["org_other"] };
  assert.equal(await workspaceMembership("user", "acme", deps), null);
  assert.equal(await workspaceMembership("user", "nope", deps), null);
  assert.equal(await workspaceMembership("user", "../acme", deps), null);
  assert.deepEqual(await workspaceMembership("user", "acme", { ...deps, listUserOrgIds: async () => ["org_acme"] }), { ...workspace, clerkOrgId: "org_acme" });
});

test("bearer wrapper accepts only OAuth tokens and separates 401 from 403", async () => {
  const request = new Request("https://public.test/acme/mcp");
  const membership = async (_id: string, slug: string) => slug === "acme" ? null : null;
  const unauthorized = await authenticateBearer(request, "acme", { verify: async () => null, membership, emails: async () => [] });
  assert.ok(unauthorized instanceof Response);
  assert.equal(unauthorized.status, 401);
  assert.match(unauthorized.headers.get("WWW-Authenticate") ?? "", /resource_metadata/);
  const session = await authenticateBearer(request, "acme", { verify: async () => ({ tokenType: "session_token", userId: "user" }), membership, emails: async () => [] });
  assert.ok(session instanceof Response);
  assert.equal(session.status, 401);
  const nonMember = await authenticateBearer(request, "acme", { verify: async () => ({ tokenType: "oauth_token", userId: "user" }), membership, emails: async () => [] });
  assert.ok(nonMember instanceof Response);
  assert.equal(nonMember.status, 403);
  assert.deepEqual(await nonMember.json(), { error: "no access" });
  const unknown = await authenticateBearer(request, "nope", { verify: async () => ({ tokenType: "oauth_token", userId: "user" }), membership, emails: async () => [] });
  assert.ok(unknown instanceof Response);
  assert.equal(unknown.status, 403);
  assert.deepEqual(await unknown.json(), { error: "no access" });
});

test("read-only tools, repository selection, visibility, paging, search, and explanations", async () => {
  assert.deepEqual(MCP_TOOL_NAMES, ["whoami", "list_files", "read_file", "search", "explain_access"]);
  assert.deepEqual(MCP_TOOL_ANNOTATIONS, { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false });
  logs.length = 0;
  const { caller, fetched } = harness();
  const who = json(await caller("whoami", {}, workspace, identity));
  assert.equal((who.repositories as { directory: string }[])[0].directory, "alice");
  assert.deepEqual((who.repositories as { groups: string[] }[])[0].groups, ["@team"]);
  assert.equal((who.repositories as { head: string }[])[0].head.length, 40);
  const listing = json(await caller("list_files", { depth: 99 }, workspace, identity));
  assert.ok((listing.files as unknown[]).length > 0);
  assert.deepEqual((listing.directories as { path: string }[]).map((e) => e.path), [".org", ".org/groups", "shared", "visible"]);
  const hidden = harness({ user: "mallory" });
  assert.equal((await hidden.caller("read_file", { path: "visible/secret.md" }, workspace, identity)).isError, true);
  const page = json(await caller("read_file", { path: "visible/readme.md", start_line: 1, max_lines: 3000 }, workspace, identity));
  assert.equal(page.max_lines, 2000);
  assert.equal((await hidden.caller("read_file", { path: "visible/missing.md" }, workspace, identity)).content[0].text, (await hidden.caller("read_file", { path: "visible/nope.md" }, workspace, identity)).content[0].text);
  const search = json(await caller("search", { query: "secret" }, workspace, identity));
  assert.equal((search.matches as unknown[]).length > 0, true);
  const hiddenSearch = json(await hidden.caller("search", { query: "secret" }, workspace, identity));
  assert.equal((hiddenSearch.matches as unknown[]).length, 0);
  assert.equal(hidden.fetched.includes("visible/secret.md"), false);
  assert.equal((await caller("search", { query: "[" , regex: true }, workspace, identity)).isError, true);
  const explanation = json(await caller("explain_access", { path: "visible/secret.md" }, workspace, identity));
  assert.equal(explanation.role, "admin");
  assert.equal((explanation.granted_by as { principal: string }).principal, "alice");
  const groupExplanation = json(await caller("explain_access", { path: "visible/readme.md" }, workspace, identity));
  assert.equal(groupExplanation.role, "write");
  assert.equal((groupExplanation.granted_by as { principal: string }).principal, "@team");
  assert.equal((await hidden.caller("explain_access", { path: "visible" }, workspace, identity)).isError, true);
  assert.equal((await caller("explain_access", { path: "shared" }, workspace, identity)).isError, true);
  const absent = harness({ user: "" });
  assert.equal((await absent.caller("whoami", {}, workspace, identity)).content[0].text.includes("no access"), true);
  const many = harness({ repos: [record, { ...record, id: "repo-2", githubRepo: "Other/Repo" }] });
  assert.equal((await many.caller("read_file", { path: "visible/readme.md" }, workspace, identity)).isError, true);
  assert.equal((await many.caller("read_file", { repo: "other/repo", path: "visible/readme.md" }, workspace, identity)).isError, undefined);
  assert.equal(logs.length > 0, true);
  assert.equal(JSON.stringify(logs).includes("hello"), false);
});

test("LRU cache, source failures, and byte limits", async () => {
  const cache = new BlobCache(2); let reads = 0;
  assert.equal(await cache.get("a", async () => { reads++; return "a"; }), "a");
  assert.equal(await cache.get("a", async () => { reads++; return "changed"; }), "a");
  assert.equal(reads, 1);
  const manyLines = Array.from({ length: 60 }, (_, i) => `needle ${i}`).join("\n");
  const synthetic = harness({
    contents: { "large.txt": "x", "binary.bin": "text\u0000binary", "many.txt": manyLines },
    extra: (model) => {
      model.entries.push({ path: "large.txt", type: "file", size: 600 * 1024 });
      model.entries.push({ path: "binary.bin", type: "file", size: 12 });
      model.entries.push({ path: "many.txt", type: "file", size: manyLines.length });
    },
  });
  const large = await synthetic.caller("read_file", { path: "large.txt" }, workspace, identity);
  assert.match(large.content[0].text, /exceeds 512 KiB/);
  assert.equal(synthetic.fetched.includes("large.txt"), false);
  const binary = await synthetic.caller("read_file", { path: "binary.bin" }, workspace, identity);
  assert.match(binary.content[0].text, /binary file/);
  const capped = json(await synthetic.caller("search", { query: "needle" }, workspace, identity));
  assert.equal((capped.matches as unknown[]).length, 50);
  assert.equal(capped.truncated, true);
  assert.ok((capped.matches as { snippet: string }[]).every((m) => m.snippet.length <= 200));
  const failed = createToolCaller({ listRepos: async () => [record], loadRepo: async () => { throw new Error("GitHub down"); }, readFile: async () => "" });
  const unavailable = await failed("list_files", {}, workspace, identity);
  assert.equal(unavailable.isError, true);
  assert.equal(unavailable.content[0].text, "unavailable, try again");
});

test("search regex guard rejects ReDoS patterns and whoami isolates failing repos", async () => {
  for (const bad of ["(a+)+$", "([a-z]+)*b", "(a|a)+$", "((a+))+", "(\\w+)\\1", "(?=a)", "a{101}", "a*a*a*a*a*a*a*a*b", "a".repeat(201)]) {
    assert.equal(isSafeRegex(bad), false, bad);
  }
  for (const good of ["foo|bar", "^##\\s+", "secret", "(foo|bar)"]) {
    assert.equal(isSafeRegex(good), true, good);
  }
  const { caller } = harness();
  for (const bad of ["(a+)+$", "([a-z]+)*b", "(?=a)", "a{101}", "a*a*a*a*a*a*a*a*b"]) {
    const res = await caller("search", { query: bad, regex: true }, workspace, identity);
    assert.equal(res.isError, true, bad);
  }
  const okSearch = json(await caller("search", { query: "secret", regex: true }, workspace, identity));
  assert.ok((okSearch.matches as unknown[]).length > 0);

  const partial = createToolCaller({
    listRepos: async () => [record, { ...record, id: "repo-2", githubRepo: "Acme/Broken" }],
    loadRepo: async (r) => {
      if (r.id === "repo-2") throw new Error("installation gone");
      const built = await modelFor("alice");
      return { record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: built.sha, model: built.model, me: built.me, visibility: visibilityMap(built.model, built.me) };
    },
    readFile: async () => "",
  });
  const who = await partial("whoami", {}, workspace, identity);
  assert.equal(who.isError, undefined);
  const body = json(who as { content: [{ text: string }] });
  const repos = body.repositories as { repo: string; directory: string; access: string }[];
  assert.equal(repos.length, 2);
  assert.deepEqual(repos.find((r) => r.repo === "Acme/Brain")?.directory, "alice");
  assert.equal(repos.find((r) => r.repo === "Acme/Broken")?.access, "unavailable");

  // explain_access reports the grant matching the effective maxRole, not a weaker trailing grant.
  const files: Record<string, string> = {
    ".org/users.yaml": "version: 2\nusers:\n  alice:\n    iss: https://idp.test\n    sub: user_alice\n",
    ".org/groups/team.yaml": "members:\n  - alice\n",
    ".permissions": "version: 2\n",
    "conflict/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n  \"@team\": read\n",
    "conflict/doc.md": "hello\n",
  };
  const model = await buildModel(
    [
      { path: ".org", type: "dir" },
      { path: ".org/groups", type: "dir" },
      { path: ".org/users.yaml", type: "file" },
      { path: ".org/groups/team.yaml", type: "file" },
      { path: ".permissions", type: "file" },
      { path: "conflict", type: "dir" },
      { path: "conflict/.permissions", type: "file" },
      { path: "conflict/doc.md", type: "file" },
    ],
    async (p) => files[p],
  );
  const grantCaller = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async (r) => ({ record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: "b".repeat(40), model, me: "alice", visibility: visibilityMap(model, "alice") }),
    readFile: async (_ctx, entry) => files[entry.path] ?? "",
  });
  const granted = json(await grantCaller("explain_access", { path: "conflict/doc.md" }, workspace, identity));
  assert.equal(granted.role, "admin");
  assert.equal((granted.granted_by as { principal: string }).principal, "alice");
});
