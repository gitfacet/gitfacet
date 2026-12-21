import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

test("permissions POST rejects missing and foreign origins before reading the body or session", async (t) => {
  // Node does not resolve Next's @ alias. Load the real handler and checkOrigin,
  // replacing only Next server dependencies with functions that must never run.
  const stub = `
    function unexpected() { throw new Error("Reached a server dependency"); }
    export { unexpected as currentIdentity, unexpected as currentSession,
      unexpected as githubApiUrl, unexpected as githubWebUrl, unexpected as readTokenForRepo,
      unexpected as findOrgRepoById, unexpected as store, unexpected as writableRepo,
      unexpected as readableRepo };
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
  const previous = process.env.APP_URL;
  t.after(() => {
    hooks.deregister();
    if (previous === undefined) delete process.env.APP_URL;
    else process.env.APP_URL = previous;
  });
  const { POST } = await import("../app/api/org/repos/[id]/permissions/route.ts");
  const url = "https://app.example.test";
  process.env.APP_URL = url;
  const ctx = { params: Promise.resolve({ id: "repo" }) };
  const request = (origin?: string) => new Request(url + "/api/org/repos/repo/permissions", {
    method: "POST",
    headers: origin ? { origin } : {},
    body: "{}",
  });
  for (const origin of [undefined, "https://elsewhere.example.test", "null"]) {
    const req = request(origin);
    const res = await POST(req, ctx);
    assert.equal(res.status, 403);
    assert.equal((await res.json()).error, "bad_origin");
    assert.equal(req.bodyUsed, false);
  }
  // The matching origin reaches ordinary body validation.
  assert.equal((await POST(request(url), ctx)).status, 400);
  delete process.env.APP_URL;
  assert.equal((await POST(request(url), ctx)).status, 403);
});
