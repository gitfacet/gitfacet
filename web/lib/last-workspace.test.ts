// A fresh session opens the workspace this device used last, else the user's first one.
import { test } from "node:test";
import assert from "node:assert/strict";
import { LAST_WORKSPACE_COOKIE, lastWorkspaceCookie, pickWorkspaceOrg } from "./last-workspace.ts";

test("opens the remembered workspace while the user still belongs to it", () => {
  assert.equal(pickWorkspaceOrg(["org_a", "org_b", "org_c"], "org_b"), "org_b");
});

test("falls back to the first workspace", () => {
  assert.equal(pickWorkspaceOrg(["org_a", "org_b"], null), "org_a");
  assert.equal(pickWorkspaceOrg(["org_a", "org_b"], undefined), "org_a");
  assert.equal(pickWorkspaceOrg(["org_a", "org_b"], ""), "org_a");
  // Left, removed, or a cookie naming someone else's workspace: never opened.
  assert.equal(pickWorkspaceOrg(["org_a", "org_b"], "org_other"), "org_a");
});

test("no workspace at all: nothing to open (onboarding)", () => {
  assert.equal(pickWorkspaceOrg([], "org_a"), null);
  assert.equal(pickWorkspaceOrg([], null), null);
});

test("cookie string", () => {
  const c = lastWorkspaceCookie("org_a");
  assert.ok(c.startsWith(`${LAST_WORKSPACE_COOKIE}=org_a;`));
  assert.match(c, /Path=\//);
  assert.match(c, /SameSite=Lax/);
});
