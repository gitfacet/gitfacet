import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

// The real route and the real server reader, with a fake facet gateway behind `fetch`. Sessions, the
// cookies and the store are replaced, and read what each case sets in `globalThis.pdfRoute`.
const REPO = "11111111-1111-4111-8111-111111111111";
const stub = `
  const state = () => globalThis.pdfRoute;
  const unexpected = () => { throw new Error("unexpected call"); };
  export const store = { getWorkspaceByOrg: async () => ({ id: "w", slug: "acme", name: "Acme" }) };
  export const findOrgRepoById = async (orgId, id) => (orgId === "org" && id === "${REPO}" ? { id, workspaceId: "w", storageProvider: "managed_github", repoSlug: "workspace", githubRepo: "o/r", defaultBranch: "main", enabled: state().enabled, provisioningState: "ready" } : null);
  export const currentSession = async () => state().session;
  export const currentIdentity = async () => (state().session ? { sub: state().user, emails: [state().user + "@acme.test"] } : null);
  export const issuerUrl = () => "https://app.example.test";
  export const cookies = async () => ({ get: () => (state().viewAs ? { value: "${REPO}:" + state().viewAs } : undefined) });
  export { unexpected as findOrgRepo, unexpected as findOrgManagedRepo, unexpected as workspaceAccess };
`;

type State = { user: string; session: { userId: string; orgId: string | null; orgRole: string } | null; enabled: boolean; viewAs: string | null };

test("a PDF is served with the caller's own rights, resolved by the gateway", async (t) => {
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
  const env = { GITACL_GATEWAY_INTERNAL_URL: "http://gateway.test", INTERNAL_API_SECRET: "s".repeat(32) };
  const previous = Object.fromEntries(Object.keys(env).map((k) => [k, process.env[k]]));
  Object.assign(process.env, env);
  const realFetch = globalThis.fetch;
  t.after(() => {
    hooks.deregister();
    globalThis.fetch = realFetch;
    delete (globalThis as Record<string, unknown>).pdfRoute;
    for (const [k, v] of Object.entries(previous)) v === undefined ? delete process.env[k] : (process.env[k] = v);
  });

  // Ada administers the repository. The gateway leaves hr/ out of Alice's facet.
  const policies: Record<string, string> = {
    ".permissions": "version: 2\ngrants:\n  alice: read\n  ada: admin\n",
    "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  ada: admin\n",
    ".org/identities.yaml": "version: 3\nidentities:\n  ada:\n    email: ada@acme.test\n  alice:\n    email: alice@acme.test\n",
  };
  const facets: Record<string, string[]> = { ada: ["guide.pdf", "hr/salaries.pdf", ...Object.keys(policies)], alice: ["guide.pdf", ".permissions", ".org/identities.yaml"] };
  const blobs: { user: string; path: string; branch: string }[] = [];
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    const body = JSON.parse(String(init.body));
    const user: string = body.caller.sub;
    if (String(url).endsWith("/branches"))
      return Response.json({ status: "ok", default_branch: "main", branches: ["main", "draft"].map((name) => ({ name, facet_commit: "f".repeat(40) })) });
    if (String(url).endsWith("/tree")) {
      const files = [...facets[user], ...(body.branch === "draft" ? ["draft.pdf"] : [])];
      const dirs = [...new Set(files.filter((p) => p.includes("/")).flatMap((p) => p.split("/").slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join("/"))))];
      return Response.json({
        status: "ok", me: user, is_repo_admin: user === "ada", facet_commit: "f".repeat(40), directory_summary: null,
        policy_files: Object.fromEntries(Object.entries(policies).filter(([p]) => files.includes(p))),
        entries: [...dirs.map((path) => ({ path, type: "dir" })), ...files.map((path) => ({ path, type: "file", size: 5000 }))],
        roles: Object.fromEntries(["", ...dirs, ...files].map((p) => [p, user === "ada" ? "admin" : "read"])),
      });
    }
    blobs.push({ user, path: body.path, branch: body.branch });
    const text = `%PDF ${body.path}`;
    return Response.json({ facet_commit: "f".repeat(40), blob_sha: "c".repeat(40), size: text.length, content_base64: Buffer.from(text).toString("base64") });
  }) as typeof fetch;

  const { GET } = await import("../app/api/org/repos/[id]/pdf/route.ts");
  const get = async (user: string, query: Record<string, string>, change: Partial<State> = {}, id = REPO) => {
    const session = { userId: user, orgId: "org", orgRole: user === "ada" ? "org:admin" : "org:member" };
    (globalThis as Record<string, unknown>).pdfRoute = { user, session, enabled: true, viewAs: null, ...change } satisfies State;
    blobs.length = 0;
    const res = await GET(new Request(`https://app.example.test/api/org/repos/${id}/pdf?${new URLSearchParams(query)}`), { params: Promise.resolve({ id }) });
    return { status: res.status, type: res.headers.get("content-type"), text: await res.text(), read: [...blobs] };
  };

  // Positive controls, so the refusals below mean something.
  assert.deepEqual(await get("ada", { path: "hr/salaries.pdf" }), { status: 200, type: "application/pdf", text: "%PDF hr/salaries.pdf", read: [{ user: "ada", path: "hr/salaries.pdf", branch: "main" }] });
  assert.equal((await get("alice", { path: "guide.pdf" })).status, 200);

  // A hidden file answers like a missing one, and is never read.
  const missing = await get("alice", { path: "hr/none.pdf" });
  assert.equal(missing.status, 404);
  assert.deepEqual(missing.read, []);
  assert.deepEqual(await get("alice", { path: "hr/salaries.pdf" }), missing);

  // "View as" narrows an admin's view, and does nothing for anyone else.
  assert.deepEqual(await get("ada", { path: "hr/salaries.pdf" }, { viewAs: "alice" }), missing);
  assert.equal((await get("ada", { path: "guide.pdf" }, { viewAs: "alice" })).status, 200);
  assert.deepEqual(await get("alice", { path: "hr/salaries.pdf" }, { viewAs: "ada" }), missing);

  // The branch asked for is the one read; an unknown one is a missing page.
  assert.deepEqual((await get("alice", { path: "draft.pdf", branch: "draft" })).read, [{ user: "alice", path: "draft.pdf", branch: "draft" }]);
  assert.deepEqual(await get("alice", { path: "draft.pdf" }), missing);
  assert.deepEqual(await get("alice", { path: "guide.pdf", branch: "secret" }), missing);

  // Signed out, another workspace, another repository, or one that isn't served.
  assert.deepEqual(await get("alice", { path: "guide.pdf" }, { session: null }), missing);
  assert.deepEqual(await get("ada", { path: "guide.pdf" }, { session: { userId: "ada", orgId: "other", orgRole: "org:admin" } }), missing);
  assert.deepEqual(await get("alice", { path: "guide.pdf" }, {}, REPO.replaceAll("1", "2")), missing);
  assert.deepEqual(await get("alice", { path: "guide.pdf" }, { enabled: false }), missing);
});
