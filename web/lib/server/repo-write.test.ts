import { test } from "node:test";
import assert from "node:assert/strict";
import { ensureGatewayParent, gatewayCommit, gitEnvironment } from "./repo-write.ts";

test("authenticated Git commands receive the configured http.extraHeader", () => {
  const auth = "Authorization: Basic Z2l0ZmFjZXQtd2ViOnRva2Vu";
  const env = gitEnvironment(auth);
  assert.equal(env.GIT_CONFIG_COUNT, "1");
  assert.equal(env.GIT_CONFIG_KEY_0, "http.extraHeader");
  assert.equal(env.GIT_CONFIG_VALUE_0, auth);
  assert.equal(env.GIT_HTTP_EXTRAHEADER, undefined);
});

test("gateway writes reject a branch that moved after the checked parent", async () => {
  const calls: string[][] = [];
  await assert.rejects(
    gatewayCommit(
      {
        gateway: "https://gateway.example",
        workspaceSlug: "workspace",
        repo: { githubRepo: "acme/repository" } as never,
        branch: "main",
        parent: "parent-sha",
        token: "identity-token",
        changes: [],
        message: "Update directory",
        upstreamHead: async () => "moved-sha",
      },
      { runGit: async (args) => { calls.push(args); return { stdout: "", stderr: "" }; } },
    ),
    (error: unknown) => error instanceof Error && (error as { status?: number }).status === 409,
  );
  assert.deepEqual(calls, []);
});

test("equal gateway parents are accepted", () => {
  assert.doesNotThrow(() => ensureGatewayParent("same-sha", "same-sha"));
});
