// node --test lib/repo-token.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import { normalizeRepo, resolveRepoToken, type RepoTokenDeps, type Workspace } from "./repo-token.ts";

const WS: Workspace = { id: "ws-1", clerkOrgId: "org_acme", slug: "acme", githubRepo: "acme/docs", githubAppInstallationId: null };
const MEMBERS: Record<string, string[]> = { org_acme: ["user_alice"] };

const deps: RepoTokenDeps = {
  findWorkspaceByRepo: async (repo) => (repo === WS.githubRepo ? WS : null),
  isOrgMember: async (org, user) => (MEMBERS[org] ?? []).includes(user),
  getRepoToken: async () => null,
};

test("normalizeRepo", () => {
  assert.equal(normalizeRepo("Acme/Docs"), "acme/docs");
  assert.equal(normalizeRepo("https://github.com/acme/docs.git"), "acme/docs");
  assert.equal(normalizeRepo("acme"), null);
  assert.equal(normalizeRepo("../etc/passwd"), null);
});

test("membre de l'org → 200 avec le jeton (null pour un dépôt public)", async () => {
  const r = await resolveRepoToken({ user_id: "user_alice", repo: "Acme/Docs" }, deps);
  assert.equal(r.status, 200);
  assert.deepEqual(r.body, { workspace_id: "ws-1", workspace_slug: "acme", repo: "acme/docs", token: null });
});

test("non-membre → 403", async () => {
  const r = await resolveRepoToken({ user_id: "user_mallory", repo: "acme/docs" }, deps);
  assert.equal(r.status, 403);
});

test("dépôt inconnu → 403 identique (pas d'énumération)", async () => {
  const r = await resolveRepoToken({ user_id: "user_alice", repo: "acme/other" }, deps);
  assert.deepEqual(r, { status: 403, body: { error: "forbidden" } });
});

test("entrées invalides → 400", async () => {
  assert.equal((await resolveRepoToken({ user_id: "alice", repo: "acme/docs" }, deps)).status, 400);
  assert.equal((await resolveRepoToken({ user_id: "user_alice" }, deps)).status, 400);
});
