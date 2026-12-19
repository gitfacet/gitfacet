import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { treeFromEntries, type ReaderCoreContext } from "./reader.ts";
import { resolveTeamDirectory } from "./team-directory.ts";
import type { RepoModel } from "./acl.ts";

const record = { id: "repo", workspaceId: "workspace", githubRepo: "acme/repo", githubRepoId: 1, installationId: null, defaultBranch: "main", private: true, enabled: true };
const workspace = { slug: "acme", name: "Acme" };
const identities = Buffer.from("version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n  bob:\n    type: user\n    sub: user_bob\n  agent-ci:\n    type: service\n    sub: mch_ci\n    owner: alice\n").toString("base64");

async function modelFor(permissions: string): Promise<RepoModel> {
  return buildModel([
    { path: ".permissions", type: "file" },
    { path: ".org/identities.yaml", type: "file" },
    { path: "eng", type: "dir" },
    { path: "eng/.permissions", type: "file" },
    { path: "eng/doc.md", type: "file" },
  ], async (path) => path === ".permissions" ? permissions : path === "eng/.permissions" ? "version: 2\ngrants:\n  alice: read\n" : path === ".org/identities.yaml" ? Buffer.from(identities, "base64").toString() : "");
}

function context(
  model: RepoModel,
  me: string | null,
  facetRoles: Record<string, string> = { "": "read" },
): ReaderCoreContext<{ source: string }> {
  return { kind: "ok", workspace, record, source: "source", sha: "a".repeat(40), model, me, tree: treeFromEntries(model.entries), facetRoles, isRepoAdmin: !!me && model.org.admins.includes(me) };
}

const readBlob = async () => ({ content_base64: identities });
const owns = async () => true;

test("team directory reads identities for a root reader", async () => {
  const model = await modelFor("version: 2\ngrants:\n  alice: read\n");
  const result = await resolveTeamDirectory(context(model, "alice"), readBlob, owns);
  assert.equal(result.kind, "ok");
  assert.deepEqual(result.kind === "ok" ? result.identities.map((i) => i.name) : [], ["alice", "bob", "agent-ci"]);
  assert.equal(result.kind === "ok" ? result.superAdmin : true, false);
});

test("repository admins preserve multiple admins and service registration", async () => {
  const model = await modelFor("version: 2\ngrants:\n  alice: admin\n  bob: admin\n");
  const result = await resolveTeamDirectory(context(model, "alice"), readBlob, owns);
  assert.equal(result.kind, "ok");
  assert.deepEqual(result.kind === "ok" ? result.identities.filter((i) => i.admin).map((i) => i.name) : [], ["alice", "bob"]);
  assert.equal(result.kind === "ok" ? result.services[0]?.registered : false, true);
});

test("unlisted and empty repositories remain joinable", async () => {
  const model = await modelFor("version: 2\ngrants:\n  alice: read\n");
  const unlisted = await resolveTeamDirectory(context(model, null), readBlob, owns);
  assert.deepEqual(unlisted, { kind: "unlisted" });
  const empty = await resolveTeamDirectory({ kind: "empty", workspace, record }, readBlob, owns);
  assert.deepEqual(empty, { kind: "unlisted" });
});

test("subfolder-only, disabled, and gateway-error contexts are hidden or failed", async () => {
  const model = await modelFor("version: 2\ngrants:\n");
  assert.deepEqual(await resolveTeamDirectory(context(model, "alice", {}), readBlob, owns), { kind: "hidden" });
  assert.deepEqual(await resolveTeamDirectory({ kind: "disabled", workspace, record }, readBlob, owns), { kind: "hidden" });
  assert.deepEqual(await resolveTeamDirectory({ kind: "error", workspace, record }, readBlob, owns), { kind: "error" });
});
