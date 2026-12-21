import test from "node:test";
import assert from "node:assert/strict";
import { authorizeDispatch } from "./ci-dispatch.ts";
import type { CiJob } from "./ci-workflow.ts";
const model = { entries: [{ path: "", type: "dir" as const }], perms: { "": { dir: "", path: ".permissions", version: 2, folder: { inherit: true, grants: [{ principal: "alice", role: "read" as const, line: 1 }] }, files: {}, errors: [] } }, org: { admins: ["alice"], groups: {}, directory: [{ name: "alice", sub: "user_a" }] } };
const job: CiJob = { id: "build", on: ["push:main"], paths: [], as: "agent-build", run: ["echo ok"], timeout_minutes: 5 };
test("dispatch reserves quota and fails closed on missing provenance", () => {
  const base = { model, job, workflowDir: "", workspaceId: "w", repoId: "r", ref: "main", headSha: "a".repeat(40), triggerEvent: "push:branch" as const, triggerIdentity: "alice", unmergedCommits: ["b".repeat(40)], runner: { repoName: "ci-0123456789abcdef01234567", org: "acme", installationId: 1 } };
  assert.equal(authorizeDispatch(base).run.reason, "missing_provenance");
  assert.equal(authorizeDispatch({ ...base, triggerEvent: "push:main", unmergedCommits: [], monthlyLimit: 4 }).run.reason, "quota_exceeded");
});
