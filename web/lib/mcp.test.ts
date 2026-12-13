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
  enabled,
  handleMcpRequest,
  isSafeRegex,
  issuer,
  matchRegexLines,
  MCP_TOOL_ANNOTATIONS,
  MCP_TOOL_NAMES,
  metadataResponse,
  publicOrigin,
  workspaceMembership,
  type LoadedRepo,
  type McpClerkClient,
  type McpIdentity,
} from "./mcp.ts";
import { memoryStore } from "./testing/memory-store.ts";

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

async function modelFor(user: string | null = "alice") {
  const model = await buildModel(walk(fixture), async (p) => fs.readFileSync(path.join(fixture, p), "utf8"));
  return { model, me: user, sha: "a".repeat(40) };
}

function harness(opts: { repos?: typeof record[]; user?: string | null; extra?: (model: RepoModel) => void; contents?: Record<string, string> } = {}) {
  const fetched: string[] = [];
  const cache = new BlobCache(2);
  const loaded = new Map<string, LoadedRepo>();
  const load = async (r: typeof record, _id: McpIdentity) => {
    let value = loaded.get(r.id);
    if (!value) {
      const me = opts.user === undefined ? "alice" : opts.user;
      const built = await modelFor(me);
      opts.extra?.(built.model);
      value = { record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: built.sha, model: built.model, me: built.me, visibility: visibilityMap(built.model, built.me ?? "") };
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
    assert.equal(publicOrigin(new Request("http://0.0.0.0/x"), { APP_URL: "https://app.gitfacet.test/sub/path" }), "https://app.gitfacet.test");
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
  const verifyDown = await authenticateBearer(request, "acme", { verify: async () => { throw new Error("clerk timeout"); }, membership, emails: async () => [] });
  assert.ok(verifyDown instanceof Response);
  assert.equal(verifyDown.status, 503);
  assert.equal(verifyDown.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await verifyDown.json(), { error: "unavailable, try again" });
  const dbDown = await authenticateBearer(request, "acme", { verify: async () => ({ tokenType: "oauth_token", userId: "user" }), membership: async () => { throw new Error("pg down"); }, emails: async () => [] });
  assert.ok(dbDown instanceof Response);
  assert.equal(dbDown.status, 503);
  assert.equal(dbDown.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await dbDown.json(), { error: "unavailable, try again" });
  const emailsDown = await authenticateBearer(request, "acme", { verify: async () => ({ tokenType: "oauth_token", userId: "user" }), membership: async () => ({ ...workspace, clerkOrgId: "org_acme" }), emails: async () => { throw new Error("clerk users down"); } });
  assert.ok(emailsDown instanceof Response);
  assert.equal(emailsDown.status, 503);
  assert.equal(emailsDown.headers.get("WWW-Authenticate"), null);
  assert.deepEqual(await emailsDown.json(), { error: "unavailable, try again" });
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
  const fileSearchRes = await caller("search", { query: "secret", path: "visible/secret.md" }, workspace, identity);
  assert.equal(fileSearchRes.isError, undefined);
  assert.deepEqual((json(fileSearchRes).matches as { path: string }[]).map((m) => m.path), ["visible/secret.md"]);
  const fetchesBeforeHiddenFileSearch = hidden.fetched.length;
  const hiddenFileSearch = await hidden.caller("search", { query: "secret", path: "visible/secret.md" }, workspace, identity);
  assert.equal(hiddenFileSearch.isError, true);
  assert.equal(hiddenFileSearch.content[0].text, "not found");
  assert.equal(hidden.fetched.length, fetchesBeforeHiddenFileSearch);
  assert.equal((await caller("search", { query: "[" , regex: true }, workspace, identity)).isError, true);
  const explanation = json(await caller("explain_access", { path: "visible/secret.md" }, workspace, identity));
  assert.equal(explanation.role, "admin");
  assert.equal((explanation.granted_by as { principal: string }).principal, "alice");
  const groupExplanation = json(await caller("explain_access", { path: "visible/readme.md" }, workspace, identity));
  assert.equal(groupExplanation.role, "write");
  assert.equal((groupExplanation.granted_by as { principal: string }).principal, "@team");
  assert.equal((await hidden.caller("explain_access", { path: "visible" }, workspace, identity)).isError, true);
  assert.equal((await caller("explain_access", { path: "shared" }, workspace, identity)).isError, true);
  const absent = harness({ user: null });
  const absentWho = json(await absent.caller("whoami", {}, workspace, identity));
  const absentRepo = (absentWho.repositories as Record<string, unknown>[])[0];
  assert.equal(absentRepo.access, "no access");
  assert.equal(absentRepo.directory, "no access");
  assert.deepEqual(absentRepo.groups, []);
  assert.equal("head" in absentRepo, false);
  assert.equal(JSON.stringify(absentWho).includes("a".repeat(40)), false);
  const absentList = json(await absent.caller("list_files", {}, workspace, identity));
  assert.deepEqual(absentList.directories, []);
  assert.deepEqual(absentList.files, []);
  assert.equal("head" in absentList, false);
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
  const byteCache = new BlobCache(10, 10);
  assert.equal(await byteCache.get("k1", async () => "123456"), "123456");
  assert.equal(byteCache.size, 1);
  assert.equal(byteCache.bytes, 6);
  assert.equal(await byteCache.get("k2", async () => "abcdef"), "abcdef");
  assert.equal(byteCache.size, 1);
  assert.equal(byteCache.bytes, 6);
  const oversized = "x".repeat(20);
  assert.equal(await byteCache.get("k3", async () => oversized), oversized);
  assert.equal(byteCache.size, 1);
  assert.equal(byteCache.bytes, 6);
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
  for (const bad of [
    "(a+)+$", "([a-z]+)*b", "(a|a)+$", "((a+))+", "(\\w+)\\1", "(?=a)", "a{101}", "a*a*a*a*a*a*a*a*b",
    "a+a+z", "a+aa+z", ".*a.*b", "(a+)(a+)", "(a+)?a+",
    "(.?)".repeat(40) + "Z", "(.?)".repeat(9) + "Z", "(a?){25}a{25}", "(a|a){25}Z", "(a|a)".repeat(10) + "Z", "a?".repeat(10) + "Z",
    "a".repeat(201),
  ]) {
    assert.equal(isSafeRegex(bad), false, bad);
  }
  for (const good of ["foo|bar", "^##\\s+", "secret", "(foo|bar)", "\\d{4}-\\d{2}-\\d{2}", "\\d{1,2}/\\d{1,2}/\\d{2,4}", "\\w+\\s+\\w+", "\\w+@\\w+\\.\\w+", "^\\s*export\\s+(?:async\\s+)?function\\s+\\w+", "foo.*bar", "(foo|bar)\\s+\\w+", "\\S+\\s+\\S+"]) {
    assert.equal(isSafeRegex(good), true, good);
  }
  const { caller } = harness();
  for (const bad of ["(a+)+$", "([a-z]+)*b", "(?=a)", "a{101}", "a*a*a*a*a*a*a*a*b", "a+a+z", ".*a.*b", "(.?)".repeat(40) + "Z"]) {
    const res = await caller("search", { query: bad, regex: true }, workspace, identity);
    assert.equal(res.isError, true, bad);
  }
  const okSearch = json(await caller("search", { query: "secret", regex: true }, workspace, identity));
  assert.ok((okSearch.matches as unknown[]).length > 0);
  const wordsSearch = await caller("search", { query: "\\w+\\s+\\w+", regex: true }, workspace, identity);
  assert.equal(wordsSearch.isError, undefined);
  assert.equal(Array.isArray(json(wordsSearch).matches), true);
  const dateSearch = await caller("search", { query: "\\d{4}-\\d{2}-\\d{2}", regex: true }, workspace, identity);
  assert.equal(dateSearch.isError, undefined);
  assert.equal(Array.isArray(json(dateSearch).matches), true);

  assert.deepEqual(matchRegexLines("\\d{4}-\\d{2}-\\d{2}", ["nope", "date 2026-12-13"], 50, 100), { indices: [1], timedOut: false });
  const t0 = performance.now();
  const timed = matchRegexLines("(.?)".repeat(40) + "Z", ["a".repeat(500)], 50, 30);
  assert.equal(timed.timedOut, true);
  assert.equal(timed.indices.length, 0);
  assert.ok(performance.now() - t0 < 250);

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

  // User listed in .org/users.yaml with zero grants receives no head SHA disclosure.
  const noGrantFiles: Record<string, string> = {
    ".org/users.yaml": "version: 2\nusers:\n  ghost:\n    sub: user_ghost\n",
    ".permissions": "version: 2\n",
    "secret.md": "classified\n",
  };
  const noGrantModel = await buildModel(
    [
      { path: ".org", type: "dir" },
      { path: ".org/users.yaml", type: "file" },
      { path: ".permissions", type: "file" },
      { path: "secret.md", type: "file" },
    ],
    async (p) => noGrantFiles[p],
  );
  const ghostIdentity: McpIdentity = { userId: "user_ghost", emails: [] };
  const ghostSha = "d".repeat(40);
  const noGrantCaller = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async (r) => ({ record: r, source: { owner: "Acme", name: "Brain", branch: "main" }, sha: ghostSha, model: noGrantModel, me: "ghost", visibility: visibilityMap(noGrantModel, "ghost") }),
    readFile: async (_ctx, entry) => noGrantFiles[entry.path] ?? "",
  });
  const ghostWho = json(await noGrantCaller("whoami", {}, workspace, ghostIdentity));
  const ghostRepo = (ghostWho.repositories as Record<string, unknown>[])[0];
  assert.equal(ghostRepo.directory, "ghost");
  assert.equal(ghostRepo.access, "directory");
  assert.deepEqual(ghostRepo.groups, []);
  assert.equal("head" in ghostRepo, false);
  assert.equal(JSON.stringify(ghostWho).includes(ghostSha), false);
  const ghostList = json(await noGrantCaller("list_files", {}, workspace, ghostIdentity));
  assert.deepEqual(ghostList.directories, []);
  assert.deepEqual(ghostList.files, []);
  assert.equal("head" in ghostList, false);
  const ghostSearch = json(await noGrantCaller("search", { query: "classified" }, workspace, ghostIdentity));
  assert.deepEqual(ghostSearch.matches, []);
  assert.equal("head" in ghostSearch, false);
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

  const clerkEmails: Record<string, { emailAddress: string; verification: { status: string } }[]> = {
    user_alice: [
      { emailAddress: "alice@acme.test", verification: { status: "verified" } },
      { emailAddress: "admin@acme.test", verification: { status: "unverified" } },
    ],
    user_mallory: [{ emailAddress: "mallory@acme.test", verification: { status: "verified" } }],
    user_carol: [{ emailAddress: "carol@acme.test", verification: { status: "verified" } }],
    user_outsider: [{ emailAddress: "outsider@globex.test", verification: { status: "verified" } }],
  };

  const getClerkClient = async (): Promise<McpClerkClient> => ({
    authenticateRequest: async (req) => {
      const authHeader = req.headers.get("authorization") ?? "";
      const token = authHeader.startsWith("Bearer ") ? authHeader.slice(7) : "";
      if (token === "tok-throw") throw new Error("clerk outage");
      const found = tokenDirectory[token];
      if (!found) return { isAuthenticated: false, tokenType: null, toAuth: () => null };
      return { isAuthenticated: true, tokenType: found.tokenType, toAuth: () => ({ userId: found.userId }) };
    },
    users: {
      getUser: async (userId) => ({ emailAddresses: clerkEmails[userId] ?? [] }),
    },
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
    rawBlobText: async (_source, sha) => {
      fetchedBlobs.push(sha);
      return "";
    },
    rawText: async (_source, _sha, p) => {
      fetchedBlobs.push(p);
      return fs.readFileSync(path.join(fixture, p), "utf8");
    },
  });

  const envEnabled: NodeJS.ProcessEnv = {
    MCP_CONNECTOR_ENABLED: "1",
    APP_URL: "https://app.gitfacet.test",
    CLERK_ISSUER: "https://clerk.test",
  };
  const envDisabled: NodeJS.ProcessEnv = { ...envEnabled, MCP_CONNECTOR_ENABLED: "0" };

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
            getClerkClient,
            membership: (uid, wsSlug) =>
              workspaceMembership(uid, wsSlug, {
                getWorkspaceBySlug: (slugArg) => store.getWorkspaceBySlug(slugArg),
                listUserOrgIds: async (uidArg) => orgsByUser.get(uidArg) ?? [],
              }),
          }),
        callTool: toolCaller,
      },
    );

  // 1. Flag off -> 404 on both connector and metadata routes.
  const disabledRes = await callRoute("acme", { token: "tok-alice", body: { jsonrpc: "2.0", id: 1, method: "initialize" }, env: envDisabled });
  assert.equal(disabledRes.status, 404);
  assert.equal(metadataResponse(new Request("https://app.gitfacet.test/.well-known/oauth-protected-resource/acme/mcp"), "acme", envDisabled).status, 404);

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
    authorization_servers: ["https://clerk.test"],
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
  const initBody = (await initRes.json()) as { result: { serverInfo: { name: string } } };
  assert.equal(initBody.result.serverInfo.name, "GitFacet");

  const listToolsRes = await callRoute("acme", { token: "tok-alice", body: { jsonrpc: "2.0", id: 2, method: "tools/list" } });
  assert.equal(listToolsRes.status, 200);
  const listToolsBody = (await listToolsRes.json()) as { result: { tools: { name: string; annotations: Record<string, boolean> }[] } };
  assert.deepEqual(listToolsBody.result.tools.map((t) => t.name), [...MCP_TOOL_NAMES]);
  for (const t of listToolsBody.result.tools) {
    assert.deepEqual(t.annotations, MCP_TOOL_ANNOTATIONS);
  }

  // 6 & 7. tools/call whoami as alice scopes strictly to Acme enabled repos and strips unverified emails.
  const rpcCall = async (token: string, name: string, args: Record<string, unknown>, id = 10) => {
    const res = await callRoute("acme", {
      token,
      body: { jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args } },
    });
    assert.equal(res.status, 200);
    return (await res.json()) as { result: { content: [{ type: "text"; text: string }]; isError?: boolean } };
  };

  const aliceWhoRpc = await rpcCall("tok-alice", "whoami", {}, 3);
  const aliceWho = json(aliceWhoRpc.result);
  assert.deepEqual(observedEmails[0], ["alice@acme.test"]);
  assert.deepEqual((aliceWho.repositories as { repo: string }[]).map((r) => r.repo), ["Acme/Brain"]);
  assert.equal((aliceWho.repositories as { directory: string; head: string }[])[0].directory, "alice");
  assert.equal((aliceWho.repositories as { directory: string; head: string }[])[0].head, "c".repeat(40));

  // 8. Other workspace's repo & disabled repo both answer identical "repository not found".
  const crossWs = await rpcCall("tok-alice", "read_file", { repo: "Globex/Secret", path: "visible/readme.md" }, 4);
  const disabledRepo = await rpcCall("tok-alice", "read_file", { repo: "Acme/Archive", path: "visible/readme.md" }, 5);
  assert.equal(crossWs.result.isError, true);
  assert.equal(disabledRepo.result.isError, true);
  assert.equal(crossWs.result.content[0].text, "repository not found");
  assert.equal(disabledRepo.result.content[0].text, "repository not found");

  // 9. ACL enforced through the real MCP route (alice reads secret; mallory gets "not found" and never fetches blob).
  const aliceSecret = await rpcCall("tok-alice", "read_file", { path: "visible/secret.md" }, 6);
  assert.equal(aliceSecret.result.isError, undefined);
  assert.match(json(aliceSecret.result).content as string, /secret/);
  const fetchesBeforeMallory = fetchedBlobs.length;
  const mallorySecret = await rpcCall("tok-mallory", "read_file", { path: "visible/secret.md" }, 7);
  assert.equal(mallorySecret.result.isError, true);
  assert.equal(mallorySecret.result.content[0].text, "not found");
  assert.equal(fetchedBlobs.length, fetchesBeforeMallory);

  // 10. Carol (member of org_acme, absent from .org/users.yaml) gets no rights and no head SHA disclosure.
  const carolWho = json((await rpcCall("tok-carol", "whoami", {}, 8)).result);
  const carolRepo = (carolWho.repositories as Record<string, unknown>[])[0];
  assert.equal(carolRepo.access, "no access");
  assert.equal("head" in carolRepo, false);
  const carolFiles = json((await rpcCall("tok-carol", "list_files", {}, 9)).result);
  assert.deepEqual(carolFiles.directories, []);
  assert.deepEqual(carolFiles.files, []);
  assert.equal("head" in carolFiles, false);

  // 11. Membership checked per call: removing alice from org_acme immediately yields 403 on the next call.
  orgsByUser.set("user_alice", []);
  const revokedRes = await callRoute("acme", {
    token: "tok-alice",
    body: { jsonrpc: "2.0", id: 11, method: "tools/call", params: { name: "read_file", arguments: { path: "visible/readme.md" } } },
  });
  assert.equal(revokedRes.status, 403);
  assert.deepEqual(await revokedRes.json(), { error: "no access" });
});
