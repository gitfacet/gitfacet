import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

test("permissions POST rejects missing, foreign, null, and unconfigured origins before reading body or server deps", async (t) => {
  // Node does not resolve Next's @/* alias. Load the real route handler and real checkOrigin,
  // replacing only Next server dependencies with functions that must never execute.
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
  const request = (origin?: string) =>
    new Request(url + "/api/org/repos/repo/permissions", {
      method: "POST",
      headers: origin ? { origin, "content-type": "application/json" } : { "content-type": "application/json" },
      body: "{}",
    });

  for (const origin of [undefined, "https://elsewhere.example.test", "null"]) {
    const req = request(origin);
    const res = await POST(req, ctx);
    assert.equal(res.status, 403, origin ?? "missing origin");
    assert.deepEqual(await res.json(), { error: "bad_origin", message: "Invalid origin" });
    assert.equal(req.bodyUsed, false, origin ?? "missing origin");
  }

  // The matching origin proceeds past checkOrigin to ordinary body validation.
  const okReq = request(url);
  const okRes = await POST(okReq, ctx);
  assert.equal(okRes.status, 400);
  assert.equal(okReq.bodyUsed, true);

  // Unconfigured or empty APP_URL fails closed.
  delete process.env.APP_URL;
  const unsetReq = request(url);
  assert.equal((await POST(unsetReq, ctx)).status, 403);
  assert.equal(unsetReq.bodyUsed, false);

  process.env.APP_URL = "";
  const emptyReq = request(url);
  assert.equal((await POST(emptyReq, ctx)).status, 403);
  assert.equal(emptyReq.bodyUsed, false);
});
