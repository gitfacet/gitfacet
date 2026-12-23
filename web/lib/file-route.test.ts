import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

// The real route and the real server reader, with a fake facet gateway behind `fetch`. Sessions, the
// store and the writer are replaced.
const REPO = "11111111-1111-4111-8111-111111111111";
const SECRET = "TOP SECRET SALARIES";
const stub = `
  const record = { id: "${REPO}", workspaceId: "w", storageProvider: "managed_github", repoSlug: "workspace", githubRepo: "o/r", defaultBranch: "main", enabled: true, provisioningState: "ready" };
  const unexpected = () => { throw new Error("unexpected call"); };
  export const store = { getWorkspaceByOrg: async () => ({ id: "w", slug: "acme", name: "Acme" }) };
  export const findOrgRepoById = async () => record;
  export const currentSession = async () => ({ userId: "u", orgId: "org", orgRole: "org:admin" });
  export const currentIdentity = async () => ({ sub: "u", emails: ["alice@acme.test"] });
  export const issuerUrl = () => "https://app.example.test";
  export const githubWebUrl = () => "https://github.example.test";
  export const noStore = (body, status = 200) => Response.json(body, { status });
  export const fail = (status, error, message) => noStore({ error, message }, status);
  export const writableRepo = async () => ({ repo: record, deps: {
    headSha: async () => "a".repeat(40), statusOf: () => null,
    createCommit: async (parent, change) => { globalThis.fileRouteCommits.push(change); return { sha: "b".repeat(40) }; } } });
  export { unexpected as findOrgRepo, unexpected as findOrgManagedRepo, unexpected as workspaceAccess, unexpected as cookies };
`;

test("saving a file uses the caller's own rights, resolved by the gateway", async (t) => {
  const data = (source: string) => ({ shortCircuit: true, url: "data:text/javascript," + encodeURIComponent(source) });
  const hooks = registerHooks({
    resolve(specifier, context, next) {
      if (specifier === "server-only") return data("");
      if (specifier === "next/headers") return data(stub);
      const local = context.parentURL?.includes("/lib/server/") && specifier.startsWith("./");
      if ((specifier.startsWith("@/lib/server/") && specifier !== "@/lib/server/reader") || local) return data(stub);
      if (specifier.startsWith("@/")) return next(new URL("../" + specifier.slice(2) + ".ts", import.meta.url).href, context);
      if (specifier === "../workspace-paths") return next(specifier + ".ts", context);
      return next(specifier, context);
    },
  });
  const env = { APP_URL: "https://app.example.test", GITACL_GATEWAY_INTERNAL_URL: "http://gateway.test", INTERNAL_API_SECRET: "s".repeat(32) };
  const previous = Object.fromEntries(Object.keys(env).map((k) => [k, process.env[k]]));
  Object.assign(process.env, env);
  const commits: { files: unknown[] }[] = ((globalThis as Record<string, unknown>).fileRouteCommits = []);
  const realFetch = globalThis.fetch;
  t.after(() => {
    hooks.deregister();
    globalThis.fetch = realFetch;
    for (const [k, v] of Object.entries(previous)) v === undefined ? delete process.env[k] : (process.env[k] = v);
  });

  // Alice writes in docs/, reads in handbook/, and the gateway leaves hr/ out of her facet.
  const files: Record<string, { role: string; text: string }> = { "docs/a.md": { role: "write", text: "old\n" }, "handbook/a.md": { role: "read", text: "read only\n" } };
  const blobs: string[] = [];
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    const body = JSON.parse(String(init.body));
    assert.deepEqual(body.caller.sub, "u");
    if (String(url).endsWith("/tree"))
      return Response.json({
        status: "ok", me: "alice", is_repo_admin: false, facet_commit: "f".repeat(40), policy_files: {}, directory_summary: null,
        entries: [{ path: "docs", type: "dir" }, { path: "handbook", type: "dir" }, ...Object.keys(files).map((path) => ({ path, type: "file", size: 10 }))],
        roles: Object.fromEntries(Object.entries(files).map(([path, f]) => [path, f.role])),
      });
    blobs.push(body.path);
    const text = files[body.path]?.text ?? SECRET;
    return Response.json({ facet_commit: "f".repeat(40), blob_sha: "c".repeat(40), size: text.length, content_base64: Buffer.from(text).toString("base64") });
  }) as typeof fetch;

  const { POST } = await import("../app/api/org/repos/[id]/file/route.ts");
  const post = async (body: object, origin = env.APP_URL) => {
    const res = await POST(new Request(`${env.APP_URL}/api/org/repos/${REPO}/file`, { method: "POST", headers: { origin }, body: JSON.stringify(body) }), { params: Promise.resolve({ id: REPO }) });
    return { status: res.status, body: await res.json() };
  };
  const digest = "0".repeat(64);

  // A hidden file answers like a missing one, and is never read.
  for (const mode of [{ preview: true }, { digest }]) {
    const hidden = await post({ path: "hr/salaries.md", baseText: "x", text: "y", ...mode });
    const missing = await post({ path: "docs/none.md", baseText: "x", text: "y", ...mode });
    assert.equal(hidden.status, 404);
    assert.deepEqual(hidden, missing);
    assert.ok(!JSON.stringify(hidden).includes(SECRET));
  }
  assert.deepEqual(blobs, []);

  // Reading isn't writing, even for a workspace admin.
  for (const mode of [{ preview: true }, { digest }]) assert.equal((await post({ path: "handbook/a.md", baseText: "read only\n", text: "y", ...mode })).status, 403);
  assert.equal((await post({ path: "docs/a.md", baseText: "old\n", text: "new\n", preview: true }, "https://evil.test")).status, 403);
  assert.equal((await post({ path: "docs/a.md", baseText: "old\n", text: "new\n" })).status, 422);
  assert.deepEqual(commits, []);

  // The size limit holds for a streamed body, which has no Content-Length, and stops reading it.
  let sent = 0;
  const endless = new ReadableStream<Uint8Array>({ pull: (c) => (sent++ < 100 ? c.enqueue(new Uint8Array(1024 * 1024).fill(32)) : c.close()) });
  const large = await POST(new Request(`${env.APP_URL}/api/org/repos/${REPO}/file`, { method: "POST", headers: { origin: env.APP_URL }, body: endless, duplex: "half" } as RequestInit), { params: Promise.resolve({ id: REPO }) });
  assert.equal(large.status, 413);
  assert.ok(sent < 10, `${sent} chunks read`);

  const change = { path: "docs/a.md", baseText: "old\n", text: "new\n" };
  const preview = await post({ ...change, preview: true });
  assert.equal(preview.status, 200);
  assert.equal(preview.body.branch, "main");
  assert.deepEqual(commits, []);
  assert.equal((await post({ ...change, digest: preview.body.digest })).status, 200);
  assert.deepEqual(commits[0].files, [{ path: "docs/a.md", text: "new\n", blob: "c".repeat(40) }]);
});
