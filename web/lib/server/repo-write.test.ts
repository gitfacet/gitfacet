import { test } from "node:test";
import assert from "node:assert/strict";
import { classifyPushFailure } from "../permissions-edit.ts";
import { commitRepoViaGateway } from "../gateway-facet.ts";
import { createHash, createHmac } from "node:crypto";

process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.test";
process.env.INTERNAL_API_SECRET = "x".repeat(32);
const input = {
  repoPath: "ws/gh/org/repo", branch: "main", caller: { iss: "https://id.test", sub: "user_1", emails: ["me@test"] },
  expectedUpstreamHead: "a".repeat(40), files: [{ path: "README.md", text: "hello" }], message: "test",
};

test("signed gateway writes bind the checked parent and accept a matching lease", async () => {
  const sha = "b".repeat(40);
  const out = await commitRepoViaGateway(input, async (_, init) => {
    const headers = init?.headers as Record<string, string>;
    const body = String(init?.body);
    assert.equal(JSON.parse(body).expected_upstream_head, input.expectedUpstreamHead);
    const canonical = ["POST", "/internal/repo/commit", headers["x-gitfacet-timestamp"], headers["x-gitfacet-nonce"], createHash("sha256").update(body).digest("hex")].join("\n");
    assert.equal(headers["x-gitfacet-signature"], "sha256=" + createHmac("sha256", process.env.INTERNAL_API_SECRET!).update(canonical).digest("hex"));
    assert.equal(headers.authorization, undefined);
    return Response.json({ sha });
  });
  assert.deepEqual(out, { sha });
});

test("gateway HTTP failures distinguish protection, moved parents, rate limits, denial and outages", async () => {
  for (const [status, message, expected] of [
    [422, "the upstream repository rejected this push due to one of its rules (protected branch, required status check)", "protected"],
    [409, "non-fast-forward", "conflict"], [409, "fast-forward: run gfct sync", "conflict"],
    [409, "fast-forward: run git pull --rebase", "conflict"], [409, "main changed during the push: run gfct sync", "conflict"],
    [409, "main changed during the push: run git pull --rebase", "conflict"], [409, "trunk changed during the push", "conflict"],
    [429, "too many pushes", "unavailable"], [403, "write not allowed", "no_write"], [401, "Authentication failed", "no_write"],
    [503, "unavailable", "unavailable"], [0, "could not resolve host", "unavailable"],
  ] as const) {
    await assert.rejects(() => commitRepoViaGateway(input, async () => {
      if (!status) throw new Error(message);
      return new Response(message, { status });
    }), (error: Error & { status?: number }) => {
      assert.equal(classifyPushFailure(error.status ?? 503, error.message), expected);
      return true;
    });
  }
});
