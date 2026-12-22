import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

const REPO = "11111111-1111-4111-8111-111111111111";
const tag = { name: "v1", oid: "a".repeat(40), target_oid: "b".repeat(40), annotated: false, tagger: null, message: null };

type World = {
  identity: { sub: string; emails: string[] } | null;
  repos: Record<string, unknown>[];
  allowed: boolean;
};

test("the tags route answers for the signed-in caller only", async (t) => {
  // Load the real route and the real gateway client. Only the server dependencies are replaced.
  const world: World = {
    identity: { sub: "user_1", emails: ["a@example.com"] },
    repos: [{ id: REPO, enabled: true, storageProvider: "byo_github", githubRepo: "Acme/Brain" }],
    allowed: true,
  };
  (globalThis as { tagsWorld?: World }).tagsWorld = world;
  const stub = `
    const world = globalThis.tagsWorld;
    export const issuerUrl = () => "https://app.example/api/auth";
    export const currentIdentity = async () => world.identity;
    export const workspaceMembership = async (sub, slug) =>
      sub === "user_1" && slug === "acme" ? { id: "ws-1", slug: "acme" } : null;
    export const store = { listWorkspaceRepos: async (id) => (id === "ws-1" ? world.repos : []) };
    export const rateLimits = () => ({ take: async () => world.allowed ? { allowed: true, retryAfter: null } : { allowed: false, retryAfter: 7 } });
  `;
  const hooks = registerHooks({
    resolve(specifier, context, next) {
      if (specifier.startsWith("@/lib/server/")) {
        return { shortCircuit: true, url: "data:text/javascript," + encodeURIComponent(stub) };
      }
      if (specifier.startsWith("@/lib/")) {
        return next(new URL("../" + specifier.slice(2) + ".ts", import.meta.url).href, context);
      }
      return next(specifier, context);
    },
  });
  const previous = { url: process.env.GITACL_GATEWAY_INTERNAL_URL, secret: process.env.INTERNAL_API_SECRET, fetch: globalThis.fetch };
  t.after(() => {
    hooks.deregister();
    globalThis.fetch = previous.fetch;
    for (const [key, value] of [["GITACL_GATEWAY_INTERNAL_URL", previous.url], ["INTERNAL_API_SECRET", previous.secret]] as const) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.example";
  process.env.INTERNAL_API_SECRET = "s".repeat(32);

  const asked: unknown[] = [];
  let answer: () => Response = () => Response.json({ status: "ok", default_branch: "main", tags: [tag], messages_truncated: false });
  globalThis.fetch = async (_url, init) => {
    asked.push(JSON.parse(String(init?.body)));
    return answer();
  };

  const { GET } = await import("../app/api/v1/workspaces/[workspace]/repos/[repoId]/tags/route.ts");
  const get = (workspace = "acme", repoId = REPO) =>
    GET(new Request("https://app.example/x"), { params: Promise.resolve({ workspace, repoId }) });

  const ok = await get();
  assert.equal(ok.status, 200);
  assert.match(ok.headers.get("cache-control")!, /no-store/);
  assert.deepEqual(await ok.json(), { tags: [tag], messages_truncated: false });
  // The gateway is asked for this caller's view: rights never come from the browser.
  assert.deepEqual(asked, [{
    repo_path: "acme/gh/Acme/Brain",
    caller: { iss: "https://app.example/api/auth", sub: "user_1", emails: ["a@example.com"] },
  }]);

  world.repos.push({ id: "managed", enabled: true, storageProvider: "managed_github", repoSlug: "docs", provisioningState: "ready" });
  await get("acme", "managed");
  assert.equal((asked.at(-1) as { repo_path: string }).repo_path, "acme/docs");

  // A member without rights on the repository gets the answer for a missing repository.
  answer = () => Response.json({ status: "unlisted", default_branch: "main", tags: [] });
  const unlisted = await get();
  const missing = await get("acme", "22222222-2222-4222-8222-222222222222");
  assert.deepEqual([unlisted.status, await unlisted.json()], [missing.status, await missing.json()]);
  assert.equal(missing.status, 404);
  answer = () => Response.json({ status: "empty", default_branch: "main", tags: [] });
  assert.deepEqual(await (await get()).json(), { tags: [], messages_truncated: false });

  answer = () => Response.json({ status: "too_many_tags", default_branch: "main", tags: [] });
  assert.equal((await get()).status, 409);
  answer = () => new Response("down", { status: 503 });
  assert.equal((await get()).status, 503);

  // None of these may reach the gateway.
  const calls = asked.length;
  assert.equal((await get("other")).status, 404);
  world.repos[1].provisioningState = "pending";
  assert.equal((await get("acme", "managed")).status, 404);
  world.repos[0].enabled = false;
  assert.equal((await get()).status, 404);
  world.repos[0].enabled = true;
  world.allowed = false;
  const slow = await get();
  assert.deepEqual([slow.status, slow.headers.get("retry-after")], [429, "7"]);
  world.identity = null;
  assert.equal((await get()).status, 401);
  assert.equal(asked.length, calls);
});
