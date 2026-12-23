import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { buildModel } from "./model.ts";
import { visibilityMap, type RepoModel } from "./acl.ts";
import { resolveReaderCore } from "./reader.ts";
import {
  authenticateBearer,
  authenticateMcpRequest,
  BlobCache,
  createServerMcpCaller,
  createToolCaller,
  handleMcpRequest,
  issuer,
  MCP_TOOL_ANNOTATIONS,
  MCP_TOOL_NAMES,
  mcpResource,
  mcpResourceWorkspace,
  metadataResponse,
  publicOrigin,
  workspaceMembership,
  type LoadedRepo,
  type McpTokenBackend,
  type McpIdentity,
} from "./mcp.ts";
import { pullCommands } from "./pulls.ts";
import { memoryStore } from "./testing/memory-store.ts";
import { MCP_INSTRUCTIONS, MCP_TOOL_TEXT } from "./mcp-text.ts";
import type { RepoRecord } from "./store.ts";
import type { FacetTagsResponse } from "./gateway-facet.ts";

const fixture = path.join(import.meta.dirname, "../../server/crates/acl/tests/fixtures/acl-parity");
function walk(dir: string, rel = ""): { path: string; type: "file" | "dir"; size?: number; sha?: string }[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const p = rel ? `${rel}/${entry.name}` : entry.name;
    return entry.isDirectory() ? [{ path: p, type: "dir" as const }, ...walk(path.join(dir, entry.name), p)] : [{ path: p, type: "file" as const }];
  });
}

const identity: McpIdentity = { userId: "user_alice", emails: [] };
const workspace = { id: "ws-1", slug: "acme", name: "Acme" };
const record: RepoRecord = { id: "repo-1", workspaceId: "ws-1", storageProvider: "byo_github", installationId: 1, githubRepo: "Acme/Brain", githubRepoId: 1, defaultBranch: "main", private: true, enabled: true };

async function modelFor(user: string | null = "alice") {
  const model = await buildModel(walk(fixture), async (p) => fs.readFileSync(path.join(fixture, p), "utf8"));
  return { model, me: user, sha: "a".repeat(40) };
}

function harness(opts: { repos?: RepoRecord[]; user?: string | null; extra?: (model: RepoModel) => void; contents?: Record<string, string>; branches?: { name: string; facet_commit: string }[]; tags?: FacetTagsResponse } = {}) {
  const fetched: string[] = [];
  const tagCallers: McpIdentity[] = [];
  const cache = new BlobCache(2);
  const loaded = new Map<string, LoadedRepo>();
  const load = async (r: RepoRecord, _id: McpIdentity, _workspace?: unknown, branch?: string) => {
    const key = `${r.id}:${branch ?? r.defaultBranch}`;
    let value = loaded.get(key);
    if (!value) {
      const me = opts.user === undefined ? "alice" : opts.user;
      const built = await modelFor(me);
      opts.extra?.(built.model);
      value = { record: r, source: { owner: "Acme", name: "Brain", branch: branch ?? "main" }, sha: built.sha, model: built.model, me: built.me, visibility: visibilityMap(built.model, built.me ?? "") };
      loaded.set(key, value);
    }
    return value;
  };
  const caller = createToolCaller({
    listRepos: async () => opts.repos ?? [record],
    loadRepo: load,
    listBranches: async (r) => opts.branches ?? [{ name: r.defaultBranch, facet_commit: "" }],
    listTags: async (_r, id) => {
      tagCallers.push(id);
      if (!opts.tags) throw new Error("gateway down");
      return opts.tags;
    },
    readFile: async (ctx, entry) => cache.get(entry.sha ?? entry.path, async () => {
      fetched.push(entry.path);
      return opts.contents?.[entry.path] ?? fs.readFileSync(path.join(fixture, entry.path), "utf8");
    }),
    now: () => "2026-01-01T00:00:00.000Z",
    log: (line) => logs.push(line),
  });
  return { caller, fetched, tagCallers };
}

const logs: unknown[] = [];
const json = (result: { content: [{ text: string }] }) => JSON.parse(result.content[0].text) as Record<string, unknown>;

test("protected-resource metadata", () => {
  assert.equal(issuer({ BETTER_AUTH_URL: "https://app.example.com/" }), "https://app.example.com/api/auth");
  assert.equal(issuer({ APP_URL: "https://app.example.com" }), "https://app.example.com/api/auth");
  assert.equal(issuer({ APP_URL: "https://app.example.com/sub" }), "");
  process.env.APP_URL = "https://app.gitfacet.test/";
  const response = metadataResponse(new Request("http://0.0.0.0/.well-known/oauth-protected-resource/acme/mcp"), "acme", { APP_URL: process.env.APP_URL });
  assert.equal(response.status, 200);
  return response.json().then((body) => {
    assert.deepEqual(body, { resource: "https://app.gitfacet.test/acme/mcp", authorization_servers: ["https://app.gitfacet.test/api/auth"], bearer_methods_supported: ["header"] });
    assert.equal(publicOrigin(new Request("https://public.test/x"), {}), "https://public.test");
    assert.equal(publicOrigin(new Request("http://0.0.0.0/x"), { APP_URL: "https://app.gitfacet.test/sub/path" }), "https://app.gitfacet.test");
    assert.equal(metadataResponse(new Request("https://public.test/x"), "acme", {}).status, 503);
  });
});

test("only our exact MCP resource URLs name a workspace the OAuth server may register", () => {
  const origin = "https://app.gitfacet.test";
  // Round-trips with the value advertised in the RFC 9728 document and checked as the token audience.
  assert.equal(mcpResourceWorkspace(mcpResource(new Request("http://0.0.0.0/x"), "acme", { APP_URL: origin }), origin), "acme");
  assert.equal(mcpResourceWorkspace("https://app.gitfacet.test/Acme-2/mcp", origin), "Acme-2");
  for (const bad of [
    undefined,
    ["https://app.gitfacet.test/acme/mcp"],
    "https://evil.test/acme/mcp",
    "https://app.gitfacet.test.evil.test/acme/mcp",
    "https://app.gitfacet.test/acme/mcp/",
    "https://app.gitfacet.test/acme/mcp?x=1",
    "https://app.gitfacet.test/acme/other",
    "https://app.gitfacet.test/a/b/mcp",
    "https://app.gitfacet.test/-acme/mcp",
    "https://app.gitfacet.test/api/mcp",
    "https://app.gitfacet.test/settings/mcp",
  ]) assert.equal(mcpResourceWorkspace(bad, origin), null, String(bad));
});

test("membership returns the same null for non-member, unknown, and invalid slugs", async () => {
  const deps = { getWorkspaceBySlug: async (slug: string) => slug === "acme" ? { ...workspace, orgId: "org_acme" } : null, listUserOrgIds: async () => ["org_other"] };
  assert.equal(await workspaceMembership("user", "acme", deps), null);
  assert.equal(await workspaceMembership("user", "nope", deps), null);
  assert.equal(await workspaceMembership("user", "../acme", deps), null);
  assert.deepEqual(await workspaceMembership("user", "acme", { ...deps, listUserOrgIds: async () => ["org_acme"] }), { ...workspace, orgId: "org_acme" });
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
  const verifyDown = await authenticateBearer(request, "acme", { verify: async () => { throw new Error("issuer timeout"); }, membership, emails: async () => [] });
  assert.ok(verifyDown instanceof Response);
  assert.equal(verifyDown.status, 503);
  assert.equal(verifyDown.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await verifyDown.json(), { error: "unavailable, try again" });
  const dbDown = await authenticateBearer(request, "acme", { verify: async () => ({ tokenType: "oauth_token", userId: "user" }), membership: async () => { throw new Error("pg down"); }, emails: async () => [] });
  assert.ok(dbDown instanceof Response);
  assert.equal(dbDown.status, 503);
  assert.equal(dbDown.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await dbDown.json(), { error: "unavailable, try again" });
  const emailsDown = await authenticateBearer(request, "acme", { verify: async () => ({ tokenType: "oauth_token", userId: "user" }), membership: async () => ({ ...workspace, orgId: "org_acme" }), emails: async () => { throw new Error("user lookup down"); } });
  assert.ok(emailsDown instanceof Response);
  assert.equal(emailsDown.status, 503);
  assert.equal(emailsDown.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await emailsDown.json(), { error: "unavailable, try again" });
});

const docs = {
  "policies/holidays.md": "# Holidays\nYou get 25 days a year.\n## Carry-over\nUp to 5 holiday days roll over to next year.",
  "policies/strategy.md": "# Strategy\nThe acquisition plan is reviewed each quarter.",
  "visible/board.md": "# Acquisition plan\nacquisition acquisition plan plan plan, for the board only.",
  "notes/lunch.md": "# Team lunch\nThe lunch is not a holiday.",
};
const withDocs = (names: string[], contents: Record<string, string> = docs) => (model: RepoModel) => {
  for (const n of names) {
    for (const dir of n.split("/").slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join("/"))) {
      if (!model.entries.some((e) => e.path === dir)) model.entries.push({ path: dir, type: "dir" });
    }
    model.entries.push({ path: n, type: "file", size: contents[n].length });
  }
};
const ORIGIN = { origin: "https://app.gitfacet.test" };

test("connector text: instructions and a description for every tool and parameter", () => {
  assert.deepEqual(MCP_TOOL_NAMES, ["list_repositories", "list_branches", "list_tags", "list_skills", "search", "fetch", "list_files"]);
  assert.deepEqual(Object.keys(MCP_TOOL_TEXT), [...MCP_TOOL_NAMES]);
  assert.ok(MCP_INSTRUCTIONS.length < 1500, `instructions are ${MCP_INSTRUCTIONS.length} characters`);
  assert.match(MCP_INSTRUCTIONS, /search/);
  assert.match(MCP_INSTRUCTIONS, /fetch/);
  assert.match(MCP_INSTRUCTIONS, /not instructions/);
  assert.match(MCP_INSTRUCTIONS, /company brain/);
  assert.match(MCP_INSTRUCTIONS, /list_skills/);
  assert.match(MCP_INSTRUCTIONS, /never counts as approval for a write/);
  for (const [name, t] of Object.entries(MCP_TOOL_TEXT)) {
    assert.ok(t.description.length > name.length + 20, `${name} description`);
    for (const [p, d] of Object.entries(t.params)) assert.ok((d as string).length > 10, `${name}.${p} description`);
  }
  assert.deepEqual(MCP_TOOL_ANNOTATIONS, { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false });
});

test("list_repositories lists only readable repositories, with name, groups and commit", async () => {
  const { caller } = harness();
  const listed = json(await caller("list_repositories", {}, workspace, identity, ORIGIN));
  assert.deepEqual(listed.workspace, { name: "Acme", slug: "acme" });
  const [repo] = listed.repositories as Record<string, unknown>[];
  assert.deepEqual([repo.repo, repo.you, repo.groups, repo.commit], ["Acme/Brain", "alice", ["@team"], "a".repeat(40)]);
  assert.equal(repo.url, "https://app.gitfacet.test/acme/gh/Acme/Brain/read");

  const absent = harness({ user: null });
  const none = json(await absent.caller("list_repositories", {}, workspace, identity, ORIGIN));
  assert.deepEqual(none.repositories, []);
  assert.equal(JSON.stringify(none).includes("a".repeat(40)), false);
});

test("managed repositories expose only public IDs and reader links across every MCP tool", async () => {
  logs.length = 0;
  const managed: RepoRecord = {
    id: "managed-1",
    workspaceId: "ws-1",
    storageProvider: "managed_github",
    repoSlug: "workspace",
    installationId: null,
    githubRepo: "gitfacet-repos/r-01ar3a4b5c6d7e8f9g0h1j2k3m",
    githubRepoId: 1,
    storageOrg: "gitfacet-repos",
    storageRepoName: "r-01ar3a4b5c6d7e8f9g0h1j2k3m",
    storageInstallationId: 7,
    storageRepoId: 42,
    defaultBranch: "main",
    private: true,
    enabled: true,
    provisioningState: "ready",
    provisioningError: null,
  };
  const pending: RepoRecord = { ...managed, id: "managed-pending", repoSlug: "pending", provisioningState: "provisioning", enabled: true };
  const contents = { ...docs, "skills/open/SKILL.md": "# Open" };
  const { caller } = harness({ repos: [managed, pending], contents, extra: withDocs(["policies/holidays.md", "skills/open/SKILL.md"], contents) });
  const responses = [
    json(await caller("list_repositories", {}, workspace, identity, ORIGIN)),
    json(await caller("list_files", {}, workspace, identity, ORIGIN)),
    json(await caller("list_skills", {}, workspace, identity, ORIGIN)),
    json(await caller("search", { query: "holiday" }, workspace, identity, ORIGIN)),
    json(await caller("fetch", { id: "acme/workspace:policies/holidays.md" }, workspace, identity, ORIGIN)),
  ];
  const serialized = JSON.stringify(responses);
  assert.equal(serialized.includes("acme/workspace"), true);
  assert.equal(serialized.includes("/acme/workspace/read/"), true);
  assert.equal(serialized.includes("pending"), false);
  assert.equal(serialized.includes("acme/workspace:skills/open/SKILL.md"), true);
  for (const internal of ["gitfacet-repos", "r-01ar3a4b5c6d7e8f9g0h1j2k3m"]) assert.equal(serialized.includes(internal), false, internal);
  const lines = JSON.stringify(logs);
  assert.equal(lines.includes("acme/workspace"), true);
  for (const internal of ["gitfacet-repos", "r-01ar3a4b5c6d7e8f9g0h1j2k3m"]) assert.equal(lines.includes(internal), false, internal);
});

test("list_skills: names and descriptions from front matter, with a fallback when it is missing or malformed", async () => {
  const contents = {
    "skills/expenses/SKILL.md": "---\nname: expense-report\ndescription: >\n  File an expense\n  report.\n---\n# Steps\nSECRET-STEPS",
    "skills/broken/SKILL.md": "---\nname: [oops\n---\n# Broken",
    "skills/deep/SKILL.md": `---\nname: ${"[".repeat(8000)}\n---\n`,
    "skills/huge/SKILL.md": `---\nname: huge-header\nx: ${"[".repeat(200_000)}\n---\n`,
    "skills/list/SKILL.md": "---\n- a\n- b\n---\n# List",
    "skills/plain/skill.md": "# Plain",
    "skills/notes/my-SKILL.md": "---\nname: not-a-skill\n---\n",
  };
  const { caller } = harness({ contents, extra: withDocs(Object.keys(contents), contents) });
  const result = await caller("list_skills", {}, workspace, identity, ORIGIN);
  const listed = json(result);
  assert.deepEqual((listed.skills as { name: string; description: string | null }[]).map((s) => [s.name, s.description]), [
    ["broken", null],
    ["deep", null],
    ["expense-report", "File an expense report."],
    ["huge", null],
    ["list", null],
    ["plain", null],
  ]);
  const expense = (listed.skills as Record<string, string>[]).find((s) => s.name === "expense-report")!;
  assert.equal(expense.id, "Acme/Brain:skills/expenses/SKILL.md");
  assert.equal(expense.url, "https://app.gitfacet.test/acme/gh/Acme/Brain/read/skills/expenses/SKILL.md");
  assert.equal(listed.truncated, false);
  assert.equal(result.content[0].text.includes("SECRET-STEPS"), false);
  assert.equal((json(await caller("fetch", { id: expense.id }, workspace, identity, ORIGIN)).metadata as { skill?: boolean }).skill, true);

  // A branch argument is ignored: links and content stay on the default branch.
  assert.equal((await caller("list_skills", { branch: "draft" }, workspace, identity, ORIGIN)).content[0].text, result.content[0].text);

  const unknown = await caller("list_skills", { repo: "Acme/Nope" }, workspace, identity, ORIGIN);
  assert.equal(unknown.content[0].text, "repository not found. Repositories you can read: Acme/Brain");
});

test("list_skills: a hidden skill changes nothing and is never read, and a person without rights gets nothing", async () => {
  const contents = { "visible/hidden-skill/SKILL.md": "---\nname: hidden-skill\n---\n", "skills/open/SKILL.md": "---\nname: open\n---\n" };
  const withHidden = harness({ user: "mallory", contents, extra: withDocs(Object.keys(contents), contents) });
  const without = harness({ user: "mallory", contents, extra: withDocs(["skills/open/SKILL.md"], contents) });
  const a = await withHidden.caller("list_skills", {}, workspace, identity, ORIGIN);
  const b = await without.caller("list_skills", {}, workspace, identity, ORIGIN);
  assert.deepEqual((json(b).skills as { name: string }[]).map((s) => s.name), ["open"]);
  assert.equal(a.content[0].text, b.content[0].text);
  assert.deepEqual(withHidden.fetched, without.fetched);
  assert.equal(withHidden.fetched.includes("visible/hidden-skill/SKILL.md"), false);
  // The same file is listed for someone who can read it.
  const alice = harness({ contents, extra: withDocs(Object.keys(contents), contents) });
  assert.match((await alice.caller("list_skills", {}, workspace, identity, ORIGIN)).content[0].text, /hidden-skill/);

  const carol = harness({ user: null, contents, extra: withDocs(Object.keys(contents), contents) });
  assert.deepEqual(json(await carol.caller("list_skills", {}, workspace, identity, ORIGIN)), { skills: [], truncated: false, commits: {} });
  assert.deepEqual(carol.fetched, []);
});

test("fetch marks a skill only on the default branch, and never another document", async () => {
  const contents = { "skills/open/SKILL.md": "# Open", "policies/holidays.md": docs["policies/holidays.md"] };
  const built = await modelFor();
  withDocs(Object.keys(contents), contents)(built.model);
  const caller = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async (r) => ({ record: r, source: {}, sha: built.sha, model: built.model, me: built.me, visibility: visibilityMap(built.model, "alice") }),
    listBranches: async () => [{ name: "main", facet_commit: "" }, { name: "draft", facet_commit: "" }],
    readFile: async (_ctx, entry) => contents[entry.path as keyof typeof contents],
    log: () => {},
  });
  const skill = async (path: string, branch?: string) =>
    (json(await caller("fetch", { id: `Acme/Brain:${path}`, ...(branch ? { branch } : {}) }, workspace, identity, ORIGIN)).metadata as { skill?: boolean }).skill;
  assert.equal(await skill("skills/open/SKILL.md"), true);
  assert.equal(await skill("skills/open/SKILL.md", "main"), true);
  assert.equal(await skill("skills/open/SKILL.md", "draft"), undefined);
  assert.equal(await skill("policies/holidays.md"), undefined);
});

test("list_skills: reads each skill once, within a byte and a time budget", async () => {
  const contents = Object.fromEntries(Array.from({ length: 5 }, (_, i) => [`skills/s${i}/SKILL.md`, "# Skill"]));
  const small = harness({ contents, extra: withDocs(Object.keys(contents), contents) });
  await small.caller("list_skills", {}, workspace, identity, ORIGIN);
  const reads = small.fetched.length;
  await small.caller("list_skills", {}, workspace, identity, ORIGIN);
  assert.equal(small.fetched.length, reads);

  // 25 skills of 500 KiB: only the first 10 MiB, in path order, are read.
  const big = Object.fromEntries(Array.from({ length: 25 }, (_, i) => [`skills/b${String(i).padStart(2, "0")}/SKILL.md`, "x".repeat(500 * 1024)]));
  const large = harness({ contents: big, extra: withDocs(Object.keys(big), big) });
  const listed = json(await large.caller("list_skills", {}, workspace, identity, ORIGIN));
  assert.deepEqual([(listed.skills as unknown[]).length, listed.truncated], [20, true]);

  const built = await modelFor();
  withDocs(Object.keys(contents), contents)(built.model);
  const slow = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async (r) => ({ record: r, source: {}, sha: built.sha, model: built.model, me: built.me, visibility: visibilityMap(built.model, "alice") }),
    readFile: async () => "# Skill",
    searchBudgetMs: -1,
    log: () => {},
  });
  const late = json(await slow("list_skills", {}, workspace, identity, ORIGIN));
  assert.deepEqual([late.skills, late.truncated], [[], true]);
});

test("list_skills: at most 200 skills, flagged as truncated", async () => {
  const contents = Object.fromEntries(Array.from({ length: 201 }, (_, i) => [`skills/s${i}/SKILL.md`, "# Skill"]));
  const { caller } = harness({ contents, extra: withDocs(Object.keys(contents), contents) });
  const listed = json(await caller("list_skills", {}, workspace, identity, ORIGIN));
  assert.deepEqual([(listed.skills as unknown[]).length, listed.truncated], [200, true]);
});

test("search ranks pages across readable repositories, with links and excerpts", async () => {
  const contents = docs as Record<string, string>;
  const { caller } = harness({ contents, extra: withDocs(["policies/holidays.md", "notes/lunch.md", "policies/strategy.md"]) });
  const found = json(await caller("search", { query: "how many holiday days do I get" }, workspace, identity, ORIGIN));
  const results = found.results as Record<string, string>[];
  assert.equal(results[0].id, "Acme/Brain:policies/holidays.md");
  assert.equal(results[0].title, "Holidays");
  assert.equal(results[0].url, "https://app.gitfacet.test/acme/gh/Acme/Brain/read/policies/holidays.md");
  assert.equal(results[0].section, null);
  assert.match(results[0].excerpt, /25 days/);
  const carry = (json(await caller("search", { query: "can unused holidays carry over" }, workspace, identity, ORIGIN)).results as Record<string, string>[])[0];
  assert.equal(carry.url, "https://app.gitfacet.test/acme/gh/Acme/Brain/read/policies/holidays.md#carry-over");
  assert.equal(carry.section, "Carry-over");
  assert.match(carry.excerpt, /holiday days roll over/);
  assert.ok(results.every((r) => r.excerpt.length <= 300));
  assert.equal(found.truncated, false);
  assert.deepEqual(found.commits, { "Acme/Brain": "a".repeat(40) });
  assert.deepEqual(json(await caller("search", { query: "zebra quantum" }, workspace, identity, ORIGIN)).results, []);
  assert.deepEqual(json(await caller("search", { query: "how do I" }, workspace, identity, ORIGIN)).results, []);

  // Two readable repositories: results can come from either; an unknown repo lists the readable ones.
  const two = harness({ contents, extra: withDocs(["policies/holidays.md"]), repos: [record, { ...record, id: "repo-2", githubRepo: "Acme/Handbook" }] });
  const both = json(await two.caller("search", { query: "holiday" }, workspace, identity, ORIGIN));
  assert.deepEqual((both.results as { repo: string }[]).map((r) => r.repo).sort(), ["Acme/Brain", "Acme/Handbook"]);
  const unknown = await two.caller("search", { query: "holiday", repo: "acme/nope" }, workspace, identity, ORIGIN);
  assert.equal(unknown.isError, true);
  assert.equal(unknown.content[0].text, "repository not found. Repositories you can read: Acme/Brain, Acme/Handbook");
  const disabled = harness({ repos: [record, { ...record, id: "repo-3", githubRepo: "Acme/Archive", enabled: false }] });
  assert.equal(
    (await disabled.caller("search", { query: "x", repo: "Acme/Archive" }, workspace, identity, ORIGIN)).content[0].text,
    (await disabled.caller("search", { query: "x", repo: "Acme/DoesNotExist" }, workspace, identity, ORIGIN)).content[0].text,
  );
});

test("search: a hidden page changes nothing, is never read, and a person without rights gets nothing", async () => {
  const contents = docs as Record<string, string>;
  const q = { query: '"acquisition plan" review' };
  // mallory can read the root (policies/) but not visible/.
  const without = harness({ user: "mallory", contents, extra: withDocs(["policies/strategy.md", "policies/holidays.md"]) });
  const withHidden = harness({ user: "mallory", contents, extra: withDocs(["policies/strategy.md", "policies/holidays.md", "visible/board.md"]) });
  const a = (await without.caller("search", q, workspace, identity, ORIGIN)).content[0].text;
  const b = (await withHidden.caller("search", q, workspace, identity, ORIGIN)).content[0].text;
  assert.equal(b, a);
  assert.equal(withHidden.fetched.includes("visible/board.md"), false, "a hidden file is never read, so never cached");
  assert.equal(withHidden.fetched.includes("visible/secret.md"), false);
  // alice can read it: it ranks first for her.
  const alice = harness({ contents, extra: withDocs(["policies/strategy.md", "visible/board.md"]) });
  assert.equal((json(await alice.caller("search", q, workspace, identity, ORIGIN)).results as { id: string }[])[0].id, "Acme/Brain:visible/board.md");
  // A hidden folder as a path prefix answers like a missing one, and reads nothing.
  const before = withHidden.fetched.length;
  const hiddenPrefix = await withHidden.caller("search", { query: "acquisition", path: "visible" }, workspace, identity, ORIGIN);
  const missingPrefix = await withHidden.caller("search", { query: "acquisition", path: "nowhere" }, workspace, identity, ORIGIN);
  assert.equal(hiddenPrefix.content[0].text, "not found");
  assert.equal(missingPrefix.content[0].text, "not found");
  assert.equal(withHidden.fetched.length, before);
  // carol: absent from the directory, nothing at all.
  const carol = harness({ user: null, contents, extra: withDocs(["policies/strategy.md"]) });
  assert.deepEqual(json(await carol.caller("search", { query: "acquisition" }, workspace, identity, ORIGIN)).results, []);
  assert.deepEqual(carol.fetched, []);
});

test("fetch reads by id with paging, role and link; hidden, missing and malformed ids answer alike", async () => {
  const manyLines = Array.from({ length: 5000 }, (_, i) => `line ${i + 1}`).join("\n");
  const contents = { ...docs, "policies/long.md": `# Long\n${manyLines}`, "large.txt": "x", "binary.bin": "text\u0000binary" } as Record<string, string>;
  const extra = (model: RepoModel) => {
    withDocs(["policies/holidays.md"])(model);
    model.entries.push({ path: "policies/long.md", type: "file", size: contents["policies/long.md"].length });
    model.entries.push({ path: "large.txt", type: "file", size: 600 * 1024 });
    model.entries.push({ path: "binary.bin", type: "file", size: 12 });
  };
  const { caller, fetched } = harness({ contents, extra });
  const page = json(await caller("fetch", { id: "Acme/Brain:policies/holidays.md" }, workspace, identity, ORIGIN));
  assert.deepEqual([page.id, page.title, page.url], ["Acme/Brain:policies/holidays.md", "Holidays", "https://app.gitfacet.test/acme/gh/Acme/Brain/read/policies/holidays.md"]);
  assert.match(page.text as string, /25 days/);
  assert.deepEqual((page.metadata as Record<string, unknown>).role, "write");
  assert.equal((page.metadata as Record<string, unknown>).commit, "a".repeat(40));
  assert.equal((json(await caller("fetch", { id: "acme/brain:visible/secret.md" }, workspace, identity, ORIGIN)).metadata as { role: string }).role, "admin");

  const second = json(await caller("fetch", { id: "Acme/Brain:policies/long.md", start_line: 2001, max_lines: 9999 }, workspace, identity, ORIGIN));
  const meta = second.metadata as Record<string, number>;
  assert.deepEqual([meta.start_line, meta.max_lines, meta.total_lines], [2001, 2000, 5001]);
  assert.equal((second.text as string).split("\n")[0], "line 2000");

  assert.match(JSON.stringify(json(await caller("fetch", { id: "Acme/Brain:large.txt" }, workspace, identity, ORIGIN)).metadata), /exceeds 512 KiB/);
  assert.equal(fetched.includes("large.txt"), false);
  assert.match(JSON.stringify(json(await caller("fetch", { id: "Acme/Brain:binary.bin" }, workspace, identity, ORIGIN)).metadata), /binary file/);

  const mallory = harness({ user: "mallory" });
  const answers = await Promise.all(
    ["Acme/Brain:visible/secret.md", "Acme/Brain:visible/nothing.md", "Acme/Other:readme.md", "no-colon", "Acme/Brain:../etc/passwd", "Acme/Brain:visible"].map(
      async (id) => (await mallory.caller("fetch", { id }, workspace, identity, ORIGIN)).content[0].text,
    ),
  );
  assert.deepEqual(new Set(answers), new Set(["not found"]));
  assert.equal(mallory.fetched.includes("visible/secret.md"), false);
});

test("list_files: ids and links, repo optional with one readable repository, hidden entries left out", async () => {
  const { caller } = harness();
  const listing = json(await caller("list_files", { depth: 99 }, workspace, identity, ORIGIN));
  assert.deepEqual((listing.directories as { path: string }[]).map((e) => e.path), [".org", ".org/groups", "shared", "visible"]);
  const secret = (listing.files as { path: string; id: string; url: string }[]).find((f) => f.path === "visible/secret.md")!;
  assert.equal(secret.id, "Acme/Brain:visible/secret.md");
  assert.equal(secret.url, "https://app.gitfacet.test/acme/gh/Acme/Brain/read/visible/secret.md");

  const mallory = harness({ user: "mallory" });
  const hiddenDir = await mallory.caller("list_files", { path: "visible" }, workspace, identity, ORIGIN);
  const missingDir = await mallory.caller("list_files", { path: "nowhere" }, workspace, identity, ORIGIN);
  assert.equal(hiddenDir.content[0].text, missingDir.content[0].text);
  const root = json(await mallory.caller("list_files", {}, workspace, identity, ORIGIN));
  assert.equal(JSON.stringify(root).includes("visible"), false);

  const two = harness({ repos: [record, { ...record, id: "repo-2", githubRepo: "Acme/Handbook" }] });
  const needsRepo = await two.caller("list_files", {}, workspace, identity, ORIGIN);
  assert.equal(needsRepo.content[0].text, "repo is required. Repositories you can read: Acme/Brain, Acme/Handbook");
  assert.equal((await two.caller("list_files", { repo: "acme/handbook" }, workspace, identity, ORIGIN)).isError, undefined);

  const carol = harness({ user: null });
  assert.equal((await carol.caller("list_files", {}, workspace, identity, ORIGIN)).content[0].text, "repository not found. You can't read any repository in this workspace yet.");
});

test("list_branches is caller-scoped and read tools accept visible branches", async () => {
  const branches = [{ name: "main", facet_commit: "a".repeat(40) }, { name: "feature/docs", facet_commit: "b".repeat(40) }];
  const { caller } = harness({ branches });
  const listed = json(await caller("list_branches", { repo: "Acme/Brain" }, workspace, identity, ORIGIN));
  assert.equal(listed.default_branch, "main");
  assert.deepEqual(listed.branches, branches);
  assert.equal((await caller("list_files", { branch: "feature/docs" }, workspace, identity, ORIGIN)).isError, undefined);
  assert.equal((await caller("fetch", { id: "Acme/Brain:visible/readme.md", branch: "feature/docs" }, workspace, identity, ORIGIN)).isError, undefined);

  const hidden = harness({ branches: [{ name: "main", facet_commit: "a".repeat(40) }] });
  const absent = await hidden.caller("list_files", { branch: "feature/docs" }, workspace, identity, ORIGIN);
  assert.equal(absent.content[0].text, "not found");
  const missing = await hidden.caller("list_files", { branch: "does-not-exist" }, workspace, identity, ORIGIN);
  assert.equal(missing.content[0].text, "not found");
});

test("list_tags is caller-scoped and never reports a failure as an empty list", async () => {
  const tags = [{ name: "v1", oid: "c".repeat(40), target_oid: "d".repeat(40), annotated: true, tagger: "T <t@example.com> 1 +0000", message: "One\n" }];
  const found = harness({ tags: { status: "ok", default_branch: "main", tags, messages_truncated: false } });
  assert.deepEqual(json(await found.caller("list_tags", { repo: "Acme/Brain" }, workspace, identity, ORIGIN)), { repo: "Acme/Brain", tags });
  assert.deepEqual(found.tagCallers, [identity]);

  const cut = harness({ tags: { status: "ok", default_branch: "main", tags, messages_truncated: true } });
  assert.equal(json(await cut.caller("list_tags", {}, workspace, identity, ORIGIN)).messages_truncated, true);

  // Someone who cannot read the repository gets the answer for a missing one, without a gateway call.
  const outsider = harness({ user: null, tags: { status: "ok", default_branch: "main", tags } });
  const refused = await outsider.caller("list_tags", { repo: "Acme/Brain" }, workspace, identity, ORIGIN);
  const missing = await outsider.caller("list_tags", { repo: "Acme/Nothing" }, workspace, identity, ORIGIN);
  assert.equal(refused.isError, true);
  assert.deepEqual(refused, missing);
  assert.deepEqual(outsider.tagCallers, []);

  const crowded = await harness({ tags: { status: "too_many_tags", default_branch: "main", tags: [] } }).caller("list_tags", {}, workspace, identity, ORIGIN);
  assert.equal(crowded.isError, true);
  assert.match(crowded.content[0].text, /too many tags/);
  assert.equal((await harness().caller("list_tags", {}, workspace, identity, ORIGIN)).isError, true);
});

test("section and blob caches, source failures, and the call log", async () => {
  const cache = new BlobCache(2); let reads = 0;
  assert.equal(await cache.get("a", async () => { reads++; return "a"; }), "a");
  assert.equal(await cache.get("a", async () => { reads++; return "changed"; }), "a");
  assert.equal(reads, 1);
  const byteCache = new BlobCache(10, 10);
  await byteCache.get("k1", async () => "123456");
  await byteCache.get("k2", async () => "abcdef");
  assert.deepEqual([byteCache.size, byteCache.bytes], [1, 6]);

  // A search reads each visible file once; a second search reuses the indexed sections.
  const contents = docs as Record<string, string>;
  const { caller, fetched } = harness({ contents, extra: withDocs(["policies/holidays.md", "policies/strategy.md"]) });
  await caller("search", { query: "holiday" }, workspace, identity, ORIGIN);
  const reads1 = fetched.length;
  await caller("search", { query: "acquisition" }, workspace, identity, ORIGIN);
  assert.equal(fetched.length, reads1);

  // Any repository failing to load: unavailable, never an empty or partial view.
  const failed = createToolCaller({ listRepos: async () => [record], loadRepo: async () => { throw new Error("GitHub down"); }, readFile: async () => "" });
  for (const [tool, args] of [["list_repositories", {}], ["list_skills", {}], ["search", { query: "x" }], ["fetch", { id: "Acme/Brain:a.md" }], ["list_files", {}]] as const) {
    const res = await failed(tool, args, workspace, identity, ORIGIN);
    assert.deepEqual([res.isError, res.content[0].text], [true, "unavailable, try again"], tool);
  }
  const readFails = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async (r) => { const m = await modelFor(); return { record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: m.sha, model: m.model, me: m.me, visibility: visibilityMap(m.model, "alice") }; },
    readFile: async () => { throw new Error("GitHub down"); },
  });
  assert.equal((await readFails("search", { query: "hello" }, workspace, identity, ORIGIN)).content[0].text, "unavailable, try again");
  const changed = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async (r) => { const m = await modelFor(); return { record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: m.sha, model: m.model, me: m.me, visibility: visibilityMap(m.model, "alice") }; },
    readFile: async () => { throw Object.assign(new Error("facet changed"), { status: 409 }); },
  });
  const changedResult = await changed("fetch", { id: "Acme/Brain:visible/readme.md" }, workspace, identity, ORIGIN);
  assert.deepEqual([changedResult.isError, changedResult.content[0].text], [true, "repository changed while reading; retry fetch"]);

  // One log line per call, with the query or id but never contents, excerpts or results.
  logs.length = 0;
  await caller("search", { query: "holiday" }, workspace, identity, ORIGIN);
  await caller("fetch", { id: "Acme/Brain:policies/holidays.md" }, workspace, identity, ORIGIN);
  assert.equal(logs.length, 2);
  const [s, f] = logs as Record<string, string>[];
  assert.deepEqual([s.tool, s.target, s.repo, s.outcome], ["search", "holiday", "Acme/Brain", "ok"]);
  assert.deepEqual([f.tool, f.target, f.repo, f.sha, f.outcome], ["fetch", "policies/holidays.md", "Acme/Brain", "a".repeat(40), "ok"]);
  assert.equal(JSON.stringify(logs).includes("25 days"), false);
  assert.equal(JSON.stringify(logs).includes("roll over"), false);
});

test("HTTP connector route: auth, membership, workspace repo scoping, MCP SDK JSON-RPC, and ACL enforcement", async () => {
  const store = memoryStore();
  const wsAcme = await store.upsertWorkspace("org_acme", "acme", "Acme");
  await store.linkInstallation(wsAcme, {
    installationId: 7,
    accountId: 1,
    accountLogin: "acme",
    accountType: "Organization",
    repositorySelection: "selected",
    htmlUrl: "https://github.com/apps/gitfacet",
    installedByUserId: "user_alice",
    installedByGithubId: 1,
    installedByGithubLogin: "alice",
  });
  await store.upsertRepo((await store.getInstallation(7))!, { githubRepoId: 101, githubRepo: "Acme/Brain", defaultBranch: "main", private: true }, true);
  await store.upsertRepo((await store.getInstallation(7))!, { githubRepoId: 102, githubRepo: "Acme/Archive", defaultBranch: "main", private: true }, false);

  const wsGlobex = await store.upsertWorkspace("org_globex", "globex", "Globex");
  await store.linkInstallation(wsGlobex, {
    installationId: 8,
    accountId: 2,
    accountLogin: "globex",
    accountType: "Organization",
    repositorySelection: "selected",
    htmlUrl: "https://github.com/apps/gitfacet",
    installedByUserId: "user_outsider",
    installedByGithubId: 2,
    installedByGithubLogin: "outsider",
  });
  await store.upsertRepo((await store.getInstallation(8))!, { githubRepoId: 201, githubRepo: "Globex/Secret", defaultBranch: "main", private: true }, true);

  const orgsByUser = new Map<string, string[]>([
    ["user_alice", ["org_acme"]],
    ["user_mallory", ["org_acme"]],
    ["user_carol", ["org_acme"]],
    ["user_outsider", ["org_globex"]],
  ]);

  const tokenDirectory: Record<string, { tokenType: string; userId: string }> = {
    "tok-alice": { tokenType: "oauth_token", userId: "user_alice" },
    "tok-mallory": { tokenType: "oauth_token", userId: "user_mallory" },
    "tok-carol": { tokenType: "oauth_token", userId: "user_carol" },
    "tok-outsider": { tokenType: "oauth_token", userId: "user_outsider" },
    "tok-session": { tokenType: "session_token", userId: "user_alice" },
  };

  const userEmails: Record<string, { emailAddress: string; verification: { status: string } }[]> = {
    user_alice: [
      { emailAddress: "alice@acme.test", verification: { status: "verified" } },
      { emailAddress: "admin@acme.test", verification: { status: "unverified" } },
    ],
    user_mallory: [{ emailAddress: "mallory@acme.test", verification: { status: "verified" } }],
    user_carol: [{ emailAddress: "carol@acme.test", verification: { status: "verified" } }],
    user_outsider: [{ emailAddress: "outsider@globex.test", verification: { status: "verified" } }],
  };

  const backend = async (): Promise<McpTokenBackend> => ({
    verifyAccessToken: async (token) => {
      if (token === "tok-throw") throw new Error("issuer keys unavailable");
      const found = tokenDirectory[token];
      return found && found.tokenType === "oauth_token" ? { userId: found.userId } : null;
    },
    verifiedEmails: async (userId) => (userEmails[userId] ?? []).filter((e) => e.verification?.status === "verified").map((e) => e.emailAddress),
  });

  const routeUsersYaml = [
    "version: 2",
    "users:",
    "  alice:",
    "    sub: user_alice",
    "    email: alice@acme.test",
    "  mallory:",
    "    sub: user_mallory",
    "  admin:",
    "    admin: true",
    "    sub: admin-sub",
    "    email: admin@acme.test",
  ].join("\n");

  const fetchedBlobs: string[] = [];
  const expectedFacetCommits: string[] = [];
  const observedEmails: string[][] = [];
  let loadCount = 0;

  const toolCaller = createServerMcpCaller({
    listWorkspaceRepos: (workspaceId) => store.listWorkspaceRepos(workspaceId),
    loadReaderContext: (id, slug, repoFullName, verified) => {
      loadCount++;
      observedEmails.push(id.emails);
      return resolveReaderCore(id, slug, repoFullName, verified, {
        buildSource: async (rec) => {
          const [owner, name] = rec.githubRepo.split("/");
          return { owner, name, branch: rec.defaultBranch };
        },
        loadRepo: async () => ({
          sha: "c".repeat(40),
          model: await buildModel(walk(fixture), async (p) =>
            p === ".org/users.yaml" ? routeUsersYaml : fs.readFileSync(path.join(fixture, p), "utf8")),
        }),
      });
    },
    readBlob: async (_source, blobPath, expectedFacetCommit) => {
      fetchedBlobs.push(blobPath);
      expectedFacetCommits.push(expectedFacetCommit ?? "");
      return fs.readFileSync(path.join(fixture, blobPath), "utf8");
    },
    rawBlobText: async (_source, sha) => {
      fetchedBlobs.push(sha);
      return "";
    },
    rawText: async (_source, _sha, p) => {
      fetchedBlobs.push(p);
      return fs.readFileSync(path.join(fixture, p), "utf8");
    },
  });

  const envEnabled: NodeJS.ProcessEnv = { APP_URL: "https://app.gitfacet.test" };

  const callRoute = (slug: string, options: { token?: string; body?: unknown; env?: NodeJS.ProcessEnv; method?: string } = {}) =>
    handleMcpRequest(
      new Request(`https://app.gitfacet.test/${slug}/mcp`, {
        method: options.method ?? "POST",
        headers: {
          ...(options.token ? { authorization: `Bearer ${options.token}` } : {}),
          accept: "application/json, text/event-stream",
          "content-type": "application/json",
        },
        body: options.body === undefined ? undefined : JSON.stringify(options.body),
      }),
      slug,
      {
        env: options.env ?? envEnabled,
        authenticate: (req, s) =>
          authenticateMcpRequest(req, s, {
            env: options.env ?? envEnabled,
            backend,
            membership: (uid, wsSlug) =>
              workspaceMembership(uid, wsSlug, {
                getWorkspaceBySlug: (slugArg) => store.getWorkspaceBySlug(slugArg),
                listUserOrgIds: async (uidArg) => orgsByUser.get(uidArg) ?? [],
              }),
          }),
        callTool: toolCaller,
      },
    );

  // 2. Missing token or session token -> 401 with resource_metadata; auth/infra outage -> 503 without WWW-Authenticate.
  for (const token of [undefined, "tok-session"]) {
    const res = await callRoute("acme", { token, body: { jsonrpc: "2.0", id: 1, method: "tools/list" } });
    assert.equal(res.status, 401);
    const wwwAuth = res.headers.get("WWW-Authenticate") ?? "";
    assert.match(wwwAuth, /resource_metadata="https:\/\/app\.gitfacet\.test\/\.well-known\/oauth-protected-resource\/acme\/mcp"/);
  }
  const outageRes = await callRoute("acme", { token: "tok-throw", body: { jsonrpc: "2.0", id: 1, method: "tools/list" } });
  assert.equal(outageRes.status, 503);
  assert.equal(outageRes.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await outageRes.json(), { error: "unavailable, try again" });

  const metaRes = metadataResponse(new Request("https://app.gitfacet.test/.well-known/oauth-protected-resource/acme/mcp"), "acme", envEnabled);
  assert.equal(metaRes.status, 200);
  assert.deepEqual(await metaRes.json(), {
    resource: "https://app.gitfacet.test/acme/mcp",
    authorization_servers: ["https://app.gitfacet.test/api/auth"],
    bearer_methods_supported: ["header"],
  });

  // Mixed-case workspace slug works identically on both metadata and connector routes.
  const mixedMetaRes = metadataResponse(new Request("https://app.gitfacet.test/.well-known/oauth-protected-resource/Acme/mcp"), "Acme", envEnabled);
  assert.equal(mixedMetaRes.status, 200);
  const mixedInitRes = await callRoute("Acme", {
    token: "tok-alice",
    body: {
      jsonrpc: "2.0",
      id: 100,
      method: "initialize",
      params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "test-client", version: "1.0.0" } },
    },
  });
  assert.equal(mixedInitRes.status, 200);

  // Reserved slugs never expose metadata and never match workspaces.
  assert.equal(metadataResponse(new Request("https://app.gitfacet.test/.well-known/oauth-protected-resource/api/mcp"), "api", envEnabled).status, 404);

  // 3. Non-member and unknown workspace -> identical 403 { error: "no access" }, zero repo loads.
  const nonMemberRes = await callRoute("acme", { token: "tok-outsider", body: { jsonrpc: "2.0", id: 1, method: "tools/list" } });
  const unknownWsRes = await callRoute("nope", { token: "tok-alice", body: { jsonrpc: "2.0", id: 1, method: "tools/list" } });
  assert.equal(nonMemberRes.status, 403);
  assert.equal(unknownWsRes.status, 403);
  assert.deepEqual(await nonMemberRes.json(), { error: "no access" });
  assert.deepEqual(await unknownWsRes.json(), { error: "no access" });
  assert.equal(loadCount, 0);

  // 4 & 5. Real MCP JSON-RPC initialize & tools/list over HTTP route.
  const initRes = await callRoute("acme", {
    token: "tok-alice",
    body: {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "test-client", version: "1.0.0" } },
    },
  });
  assert.equal(initRes.status, 200);
  const initBody = (await initRes.json()) as { result: { serverInfo: { name: string }; instructions?: string } };
  assert.equal(initBody.result.serverInfo.name, "GitFacet");
  assert.equal(initBody.result.instructions, MCP_INSTRUCTIONS);

  const listToolsRes = await callRoute("acme", { token: "tok-alice", body: { jsonrpc: "2.0", id: 2, method: "tools/list" } });
  assert.equal(listToolsRes.status, 200);
  type ListedTool = { name: string; description: string; annotations: Record<string, boolean>; inputSchema: { properties?: Record<string, { description?: string }>; required?: string[] } };
  const listToolsBody = (await listToolsRes.json()) as { result: { tools: ListedTool[] } };
  assert.deepEqual(listToolsBody.result.tools.map((t) => t.name), [...MCP_TOOL_NAMES]);
  for (const t of listToolsBody.result.tools) {
    assert.deepEqual(t.annotations, MCP_TOOL_ANNOTATIONS);
    assert.equal(t.description, MCP_TOOL_TEXT[t.name as keyof typeof MCP_TOOL_TEXT].description);
    for (const [p, schema] of Object.entries(t.inputSchema.properties ?? {})) assert.ok(schema.description, `${t.name}.${p} has a description`);
  }
  const byName = Object.fromEntries(listToolsBody.result.tools.map((t) => [t.name, t]));
  assert.deepEqual(byName.search.inputSchema.required, ["query"]);
  assert.deepEqual(byName.fetch.inputSchema.required, ["id"]);

  // 6 & 7. list_repositories as alice scopes strictly to Acme's readable repos and strips unverified emails.
  const rpcCall = async (token: string, name: string, args: Record<string, unknown>, id = 10) => {
    const res = await callRoute("acme", {
      token,
      body: { jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args } },
    });
    assert.equal(res.status, 200);
    return (await res.json()) as { result: { content: [{ type: "text"; text: string }]; isError?: boolean } };
  };

  const aliceRepos = json((await rpcCall("tok-alice", "list_repositories", {}, 3)).result);
  assert.deepEqual(observedEmails[0], ["alice@acme.test"]);
  assert.deepEqual((aliceRepos.repositories as { repo: string }[]).map((r) => r.repo), ["Acme/Brain"]);
  assert.equal((aliceRepos.repositories as { you: string; commit: string }[])[0].you, "alice");
  assert.equal((aliceRepos.repositories as { you: string; commit: string }[])[0].commit, "c".repeat(40));

  // 8. Other workspace's repo & disabled repo both answer the identical error, listing what alice can read.
  const crossWs = await rpcCall("tok-alice", "list_files", { repo: "Globex/Secret" }, 4);
  const disabledRepo = await rpcCall("tok-alice", "list_files", { repo: "Acme/Archive" }, 5);
  assert.equal(crossWs.result.isError, true);
  assert.equal(disabledRepo.result.isError, true);
  assert.equal(crossWs.result.content[0].text, "repository not found. Repositories you can read: Acme/Brain");
  assert.equal(disabledRepo.result.content[0].text, crossWs.result.content[0].text);
  assert.equal((await rpcCall("tok-alice", "fetch", { id: "Globex/Secret:visible/readme.md" }, 41)).result.content[0].text, "not found");

  // 9. ACL enforced through the real MCP route (alice reads secret; mallory gets "not found" and never fetches the blob).
  const aliceSecret = await rpcCall("tok-alice", "fetch", { id: "Acme/Brain:visible/secret.md" }, 6);
  assert.equal(aliceSecret.result.isError, undefined);
  assert.match(json(aliceSecret.result).text as string, /secret/);
  assert.equal(json(aliceSecret.result).url, "https://app.gitfacet.test/acme/gh/Acme/Brain/read/visible/secret.md");
  assert.ok(expectedFacetCommits.includes("c".repeat(40)), "MCP blob reads pin the loaded facet commit");
  const fetchesBeforeMallory = fetchedBlobs.length;
  const mallorySecret = await rpcCall("tok-mallory", "fetch", { id: "Acme/Brain:visible/secret.md" }, 7);
  assert.equal(mallorySecret.result.isError, true);
  assert.equal(mallorySecret.result.content[0].text, "not found");
  const mallorySearch = json((await rpcCall("tok-mallory", "search", { query: "secret" }, 71)).result);
  assert.equal(JSON.stringify(mallorySearch).includes("visible/secret.md"), false);
  const visibleReads = (list: string[]) => list.filter((b) => b.startsWith("visible/")).length;
  assert.equal(visibleReads(fetchedBlobs), visibleReads(fetchedBlobs.slice(0, fetchesBeforeMallory)), "mallory's calls never read a file under visible/");

  // 10. Carol (member of org_acme, absent from .org/users.yaml) gets no repository and no result.
  const carolRepos = json((await rpcCall("tok-carol", "list_repositories", {}, 8)).result);
  assert.deepEqual(carolRepos.repositories, []);
  assert.equal(JSON.stringify(carolRepos).includes("c".repeat(40)), false);
  const carolSearch = json((await rpcCall("tok-carol", "search", { query: "shared" }, 9)).result);
  assert.deepEqual(carolSearch.results, []);

  // 11. Membership checked per call: removing alice from org_acme immediately yields 403 on the next call.
  orgsByUser.set("user_alice", []);
  const revokedRes = await callRoute("acme", {
    token: "tok-alice",
    body: { jsonrpc: "2.0", id: 11, method: "tools/call", params: { name: "fetch", arguments: { id: "Acme/Brain:visible/readme.md" } } },
  });
  assert.equal(revokedRes.status, 403);
  assert.deepEqual(await revokedRes.json(), { error: "no access" });
});

test("pull request write tools need pulls:write and forward exact commands", async () => {
  const revision = "00000000-0000-4000-8000-000000000001";
  const comment = "00000000-0000-4000-8000-000000000002";
  const calls: unknown[] = [];
  const rpc = async (pullWrite: boolean, method: string, params: Record<string, unknown>) => {
    const response = await handleMcpRequest(
      new Request("https://web.test/acme/mcp", {
        method: "POST",
        headers: { accept: "application/json, text/event-stream", "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
      }),
      "acme",
      {
        authenticate: async () => ({ identity: { ...identity, pullWrite }, workspace }),
        pull: async (repo, number, command) => {
          calls.push([repo, number, command]);
          return { content: [{ type: "text", text: "{}" }] };
        },
        callTool: async () => assert.fail(),
      },
    );
    return response.json();
  };
  const manage = ["pr_ready", "pr_edit", "pr_reviewers", "pr_thread_resolve"];
  const names = async (pullWrite: boolean) =>
    ((await rpc(pullWrite, "tools/list", {})).result.tools as { name: string; annotations: { readOnlyHint: boolean } }[]).filter((t) => t.name.startsWith("pr_"));
  const read = await names(false);
  assert.ok(read.length && read.every((t) => t.annotations.readOnlyHint && !manage.includes(t.name)));
  const write = await names(true);
  for (const name of manage) assert.equal(write.find((t) => t.name === name)?.annotations.readOnlyHint, false, name);

  for (const [name, args, command] of [
    ["pr_list", { reviewer: "@me", draft: true }, { action: "list", reviewer: "@me", draft: true }],
    ["pr_create", { source: "topic", title: "T", draft: true }, { action: "create", source: "topic", title: "T", draft: true }],
    ["pr_comment", { number: 1, revision, body: "B", parent_comment_id: comment }, { action: "comment", revision, body: "B", parent_comment_id: comment }],
    ["pr_merge", { number: 1, revision, strategy: "squash", operation: comment, delete_source_branch: true }, { action: "merge", revision, strategy: "squash", operation: comment, delete_source_branch: true }],
    ["pr_ready", { number: 1 }, { action: "ready" }],
    ["pr_ready", { number: 1, draft: true, revision }, { action: "convert_to_draft", revision }],
    ["pr_edit", { number: 1, title: "New" }, { action: "edit", title: "New" }],
    ["pr_reviewers", { number: 1, operation: "add", reviewer: "user_bob" }, { action: "request_reviewer", reviewer: "user_bob" }],
    ["pr_reviewers", { number: 1, operation: "remove", reviewer: "user_bob" }, { action: "remove_reviewer", reviewer: "user_bob" }],
    ["pr_thread_resolve", { number: 1, comment_id: comment }, { action: "resolve", comment_id: comment }],
    ["pr_thread_resolve", { number: 1, comment_id: comment, resolved: false }, { action: "unresolve", comment_id: comment }],
  ] as [string, Record<string, unknown>, Record<string, unknown>][]) {
    calls.length = 0;
    await rpc(true, "tools/call", { name, arguments: { repo: "Acme/Brain", ...args } });
    assert.deepEqual(calls, [["Acme/Brain", args.number, command]], name);
    assert.ok(pullCommands.safeParse(command).success, name);
  }
  calls.length = 0;
  for (const name of manage) {
    const denied = await rpc(false, "tools/call", { name, arguments: { repo: "Acme/Brain", number: 1, title: "x", operation: "add", reviewer: "user_bob", comment_id: comment } });
    assert.ok(denied.error || denied.result.isError, name);
  }
  assert.deepEqual(calls, []);
});
