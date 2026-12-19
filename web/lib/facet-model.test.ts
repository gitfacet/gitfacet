import { test } from "node:test";
import assert from "node:assert/strict";
import { buildFacetRepoFromTree, formatGroupSummary } from "./facet-model.ts";
import { folderAccess } from "./folder-access.ts";
import { createToolCaller } from "./mcp.ts";
import type { FacetTreeResponse } from "./gateway-facet.ts";

const entry = (path: string, type: "file" | "dir" = "file") => ({ path, type });
const base = (overrides: Partial<FacetTreeResponse> = {}): FacetTreeResponse => ({
  status: "ok", me: "alice", is_repo_admin: false, facet_commit: "a".repeat(40),
  entries: [entry(".permissions"), entry(".org/identities.yaml"), entry(".org/groups/eng.yaml"), entry("eng", "dir"), entry("eng/doc.md")],
  policy_files: {
    ".permissions": "version: 2\ngrants:\n  alice: admin\n",
    ".org/identities.yaml": "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n",
    ".org/groups/eng.yaml": "members:\n  - alice\n",
  },
  roles: { "": "admin", eng: "admin", "eng/doc.md": "read" },
  directory_summary: { people: ["alice", "bob"], services: [], groups: ["@all", "@eng"], hidden_parent_dirs: [] },
  ...overrides,
});

test("facet model maps every non-visible state without throwing", async () => {
  const emptyRepo = await buildFacetRepoFromTree(base({ status: "empty_repo", me: null, entries: [], policy_files: {}, roles: {}, directory_summary: null, facet_commit: null }));
  assert.equal(emptyRepo.emptyRepo, true);
  assert.equal(emptyRepo.me, null);
  const unlisted = await buildFacetRepoFromTree(base({ status: "unlisted", me: null }));
  assert.equal(unlisted.me, null);
  assert.equal(unlisted.tree.children?.length, 0);
  const empty = await buildFacetRepoFromTree(base({ status: "empty", entries: [], policy_files: {}, roles: {}, directory_summary: null, facet_commit: null }));
  assert.equal(empty.me, "alice");
  assert.equal(empty.tree.children?.length, 0);
  const hidden = await buildFacetRepoFromTree(base({ status: "hidden", me: null }));
  assert.equal(hidden.me, null);
});

test("facet model preserves parsed metadata without overwriting caller_groups or .org/groups", async () => {
  const response = base({
    caller_groups: ["eng", "ops"],
    directory_summary: {
      people: ["alice", "bob", "carol"],
      services: ["agent-ci"],
      groups: ["@all", "@eng", "@ops", "@sec"],
      hidden_parent_dirs: ["eng"],
    },
    policy_files: {
      ".permissions": "version: 2\ngrants:\n  alice: admin\n",
      ".org/identities.yaml": "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n  bob:\n    type: user\n    email: bob@example.test\n",
      ".org/groups/eng.yaml": "members:\n  - bob\n",
    },
  });
  const loaded = await buildFacetRepoFromTree(response);
  assert.deepEqual(loaded.model.org.admins, ["alice"]);
  assert.deepEqual(loaded.model.org.groups.eng, ["bob"]);
  assert.deepEqual(loaded.model.org.groups.ops, ["alice"]);
  assert.deepEqual(loaded.model.org.groups.sec, []);
  assert.deepEqual(loaded.hiddenParentDirs, ["eng"]);
  assert.equal(loaded.model.org.directory?.find((i) => i.name === "agent-ci")?.type, "service");
  assert.equal(loaded.model.org.directory?.find((i) => i.name === "bob")?.email, "bob@example.test");
});

test("folder admin without root .org/ keeps own caller_groups and gets group names for folderAccess without leaking hidden group members", async () => {
  const loaded = await buildFacetRepoFromTree(base({
    me: "dave",
    is_repo_admin: false,
    entries: [entry("eng", "dir"), entry("eng/.permissions"), entry("eng/doc.md")],
    policy_files: { "eng/.permissions": "version: 2\ninherit: false\ngrants:\n  dave: admin\n" },
    roles: { eng: "admin", "eng/doc.md": "admin" },
    caller_groups: ["eng"],
    directory_summary: {
      people: ["alice", "bob", "dave"],
      services: [],
      groups: ["@all", "@eng", "@ops"],
      hidden_parent_dirs: ["eng"],
    },
  }));
  assert.deepEqual(loaded.model.org.groups.eng, ["dave"]);
  assert.deepEqual(loaded.model.org.groups.ops, []);
  assert.deepEqual(loaded.hiddenParentDirs, ["eng"]);
  const access = folderAccess(loaded.model, "dave", "eng", "dir", loaded.facetRoles, loaded.hiddenParentDirs);
  assert.equal(access.kind, "edit");
  if (access.kind === "edit") {
    assert.equal(access.hiddenParents, true);
    assert.deepEqual(access.groups, ["@all", "@eng", "@ops"]);
  }
});

test("non-admin subfolder-only reader keeps own caller_groups for MCP list_repositories", async () => {
  const loaded = await buildFacetRepoFromTree(base({
    me: "bob",
    is_repo_admin: false,
    entries: [entry("eng", "dir"), entry("eng/doc.md")],
    policy_files: {},
    roles: { eng: "read", "eng/doc.md": "read" },
    caller_groups: ["eng"],
    directory_summary: null,
  }));
  assert.deepEqual(loaded.model.org.groups.eng, ["bob"]);
  const record = { id: "r", workspaceId: "w", githubRepo: "acme/repo", githubRepoId: 1, installationId: null, defaultBranch: "main", private: true, enabled: true };
  const caller = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async () => ({ record, source: {}, sha: loaded.sha, model: loaded.model, me: loaded.me, visibility: new Map([["eng/doc.md", { role: "read" as const, vis: "full" as const }]]) }),
    readFile: async () => "",
  });
  const result = await caller("list_repositories", {}, { id: "w", slug: "acme", name: "Acme" }, { userId: "user_bob", emails: [] });
  const payload = JSON.parse(result.content[0].text) as { repositories: { groups: string[] }[] };
  assert.deepEqual(payload.repositories[0].groups, ["@eng"]);
});

test("folder access combines gateway hidden parent directories with local rules", async () => {
  const loaded = await buildFacetRepoFromTree(base({ caller_groups: [], directory_summary: { people: ["alice"], services: [], groups: ["@all"], hidden_parent_dirs: ["eng"] } }));
  const access = folderAccess(loaded.model, "alice", "eng", "dir", loaded.facetRoles, loaded.hiddenParentDirs);
  assert.equal(access.kind, "edit");
  assert.equal(access.kind === "edit" && access.hiddenParents, true);
});

test("MCP list_repositories exposes caller groups from the facet response", async () => {
  const loaded = await buildFacetRepoFromTree(base({ caller_groups: ["eng"] }));
  const record = { id: "r", workspaceId: "w", githubRepo: "acme/repo", githubRepoId: 1, installationId: null, defaultBranch: "main", private: true, enabled: true };
  const caller = createToolCaller({
    listRepos: async () => [record],
    loadRepo: async () => ({ record, source: {}, sha: loaded.sha, model: loaded.model, me: loaded.me, visibility: new Map([["eng/doc.md", { role: "read" as const, vis: "full" as const }]]) }),
    readFile: async () => "",
  });
  const result = await caller("list_repositories", {}, { id: "w", slug: "acme", name: "Acme" }, { userId: "user_alice", emails: [] });
  const payload = JSON.parse(result.content[0].text) as { repositories: { groups: string[] }[] };
  assert.deepEqual(payload.repositories[0].groups, ["@eng"]);
});

test("formatGroupSummary hides empty or partial membership when .org/groups file is absent", async () => {
  const readable = await buildFacetRepoFromTree(base({
    entries: [
      entry(".permissions"),
      entry(".org/identities.yaml"),
      entry(".org/groups/eng.yaml"),
      entry(".org/groups/empty.yml"),
      entry("eng", "dir"),
      entry("eng/doc.md"),
    ],
    policy_files: {
      ".permissions": "version: 2\ngrants:\n  alice: admin\n",
      ".org/identities.yaml": "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n",
      ".org/groups/eng.yaml": "members:\n  - alice\n  - bob\n",
      ".org/groups/empty.yml": "members: []\n",
    },
  }));
  assert.equal(formatGroupSummary(readable.model, "@all"), "Everyone signed in to the workspace");
  assert.equal(formatGroupSummary(readable.model, "@missing"), "Unknown group: no file in .org/groups/");
  assert.equal(formatGroupSummary(readable.model, "@eng"), "Group · 2 members: alice, bob");
  assert.equal(formatGroupSummary(readable.model, "@empty"), "Group · no members");

  const folderAdmin = await buildFacetRepoFromTree(base({
    me: "dave",
    is_repo_admin: false,
    entries: [entry("eng", "dir"), entry("eng/.permissions"), entry("eng/doc.md")],
    policy_files: { "eng/.permissions": "version: 2\ninherit: false\ngrants:\n  dave: admin\n" },
    roles: { eng: "admin", "eng/doc.md": "admin" },
    caller_groups: ["eng"],
    directory_summary: {
      people: ["alice", "bob", "dave"],
      services: [],
      groups: ["@all", "@eng", "@ops"],
      hidden_parent_dirs: ["eng"],
    },
  }));
  assert.equal(formatGroupSummary(folderAdmin.model, "@eng"), "Group");
  assert.equal(formatGroupSummary(folderAdmin.model, "@ops"), "Group");
});
