import { test } from "node:test";
import assert from "node:assert/strict";
import { classifyPushFailure } from "../permissions-edit.ts";
import { classifyGatewayOutput, ensureGatewayParent, gitEnvironment } from "./repo-write-git.ts";

test("authenticated Git commands receive the configured http.extraHeader", () => {
  const auth = "Authorization: Basic Z2l0ZmFjZXQtd2ViOnRva2Vu";
  const env = gitEnvironment(auth);
  assert.equal(env.GIT_CONFIG_COUNT, "1");
  assert.equal(env.GIT_CONFIG_KEY_0, "http.extraHeader");
  assert.equal(env.GIT_CONFIG_VALUE_0, auth);
  assert.equal(env.GIT_HTTP_EXTRAHEADER, undefined);
});

test("gateway writes reject a branch that moved after the checked parent", () => {
  assert.throws(
    () => ensureGatewayParent("parent-sha", "moved-sha"),
    (error: unknown) => error instanceof Error && (error as { status?: number }).status === 409,
  );
});

test("equal gateway parents are accepted", () => {
  assert.doesNotThrow(() => ensureGatewayParent("same-sha", "same-sha"));
});

test("classifyGatewayOutput distinguishes protected branches, conflicts, denials, and 503", () => {
  const protectedOut = classifyGatewayOutput(
    "remote: git-acl: denied: refs/heads/main: upstream: rule violation (protected branch, required status check)",
  );
  assert.equal(protectedOut.status, 409);
  assert.equal(classifyPushFailure(protectedOut.status, protectedOut.message), "protected");

  const conflictOut = classifyGatewayOutput("! [rejected] HEAD -> main (non-fast-forward)");
  assert.equal(conflictOut.status, 409);
  assert.equal(classifyPushFailure(conflictOut.status, conflictOut.message), "conflict");

  const gwFastForwardOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> main (git-acl: denied: refs/heads/main: fast-forward: run gfct sync and push again (shallow clone: git pull --rebase))",
  );
  assert.equal(gwFastForwardOut.status, 409);
  assert.equal(classifyPushFailure(gwFastForwardOut.status, gwFastForwardOut.message), "conflict");

  const legacyFastForwardOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> main (git-acl: denied: refs/heads/main: fast-forward: run git pull --rebase and push again)",
  );
  assert.equal(legacyFastForwardOut.status, 409);
  assert.equal(classifyPushFailure(legacyFastForwardOut.status, legacyFastForwardOut.message), "conflict");

  const gwMovedOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> main (git-acl: denied: refs/heads/main: upstream: main changed during the push: run gfct sync and push again (shallow clone: git pull --rebase))",
  );
  assert.equal(gwMovedOut.status, 409);
  assert.equal(classifyPushFailure(gwMovedOut.status, gwMovedOut.message), "conflict");

  const legacyMovedOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> main (git-acl: denied: refs/heads/main: upstream: main changed during the push: run git pull --rebase and push again)",
  );
  assert.equal(legacyMovedOut.status, 409);
  assert.equal(classifyPushFailure(legacyMovedOut.status, legacyMovedOut.message), "conflict");

  const gwTrunkMovedOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> trunk (git-acl: denied: refs/heads/trunk: upstream: trunk changed during the push: run gfct sync and push again (shallow clone: git pull --rebase))",
  );
  assert.equal(gwTrunkMovedOut.status, 409);
  assert.equal(classifyPushFailure(gwTrunkMovedOut.status, gwTrunkMovedOut.message), "conflict");

  const gwRateLimitOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> main (git-acl: denied: refs/heads/main: rate-limit: too many pushes, retry in one minute)",
  );
  assert.equal(gwRateLimitOut.status, 503);
  assert.equal(classifyPushFailure(gwRateLimitOut.status, gwRateLimitOut.message), "unavailable");

  const deniedOut = classifyGatewayOutput(
    "! [remote rejected] HEAD -> main (git-acl: denied: dev/.permissions: unauthorized: write not allowed on this path)",
  );
  assert.equal(deniedOut.status, 403);
  assert.equal(classifyPushFailure(deniedOut.status, deniedOut.message), "no_write");

  const auth401Out = classifyGatewayOutput("fatal: Authentication failed for 'https://git.gitfacet.com/acme/gh/acme/docs.git/'");
  assert.equal(auth401Out.status, 403);
  assert.equal(classifyPushFailure(auth401Out.status, auth401Out.message), "no_write");

  const netOut = classifyGatewayOutput("fatal: unable to access 'https://git.example/': Could not resolve host");
  assert.equal(netOut.status, 503);
  assert.equal(classifyPushFailure(netOut.status, netOut.message), "unavailable");
});
