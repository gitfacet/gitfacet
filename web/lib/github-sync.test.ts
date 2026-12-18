// syncInstallation (§4.3.6): add, remove, rename, missing installation, pagination, `enabled`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createGitHubClient, type GhInstallation, type GhRepo } from "./github-app.ts";
import { syncInstallation, type SyncDeps } from "./github-sync.ts";
import { fakeFetch, memoryStore } from "./testing/memory-store.ts";

const repo = (id: number, full: string, extra: Partial<GhRepo> = {}): GhRepo => ({
  id, full_name: full, name: full.split("/")[1], private: true, default_branch: "main", ...extra,
});

async function setup(opts: { selection?: "all" | "selected"; pages: GhRepo[][]; gone?: boolean; suspended?: boolean }) {
  const store = memoryStore();
  const ws = await store.upsertWorkspace("org_acme", "acme", "Acme");
  await store.linkInstallation(ws, {
    installationId: 7, accountId: 1, accountLogin: "acme", accountType: "Organization", repositorySelection: "selected",
    htmlUrl: "x", installedByUserId: "user_a", installedByGithubId: 1, installedByGithubLogin: "a",
  });
  const inst: GhInstallation = {
    id: 7, account: { id: 1, login: "Acme", type: "Organization" }, repository_selection: opts.selection ?? "selected",
    html_url: "https://github.com/organizations/acme/settings/installations/7", suspended_at: opts.suspended ? "2026-12-01T00:00:00Z" : null,
  };
  const routes: Parameters<typeof fakeFetch>[0] = {
    "GET /app/installations/7": () => (opts.gone ? { status: 404, body: {} } : { status: 200, body: inst }),
  };
  opts.pages.forEach((page, i) => {
    const q = i === 0 ? "?per_page=100" : `?per_page=100&page=${i + 1}`;
    const next = i + 1 < opts.pages.length ? { link: `<https://api.test/installation/repositories?per_page=100&page=${i + 2}>; rel="next"` } : undefined;
    routes[`GET /installation/repositories${q}`] = () => ({ status: 200, body: { total_count: 0, repositories: page }, headers: next });
  });
  const f = fakeFetch(routes);
  const forgotten: number[] = [];
  const deps: SyncDeps = {
    store,
    client: createGitHubClient({ apiUrl: "https://api.test", webUrl: "https://web.test", fetch: f }),
    appJwt: () => "app-jwt",
    metadataToken: async () => "ghs_META",
    forgetTokens: (id) => void forgotten.push(id),
    log: () => {},
  };
  return { store, deps, forgotten, f };
}

test("adds across multiple pages; enabled = true for selected repositories", async () => {
  const s = await setup({ pages: [[repo(1, "Acme/One")], [repo(2, "acme/two", { private: false, default_branch: "trunk" })]] });
  assert.equal(await syncInstallation(7, s.deps), "synced");
  const repos = s.store.state.repos.sort((a, b) => a.githubRepoId - b.githubRepoId);
  assert.deepEqual(repos.map((r) => [r.githubRepo, r.enabled, r.private, r.defaultBranch]), [
    ["acme/one", true, true, "main"],
    ["acme/two", true, false, "trunk"],
  ]);
  assert.ok(s.store.state.installations[0].lastSyncedAt);
  assert.equal(s.store.state.installations[0].lastSyncError, null);
  assert.deepEqual(s.forgotten, [7]);
  assert.ok(s.f.log.every((l) => !l.path.startsWith("/user")), "never uses a user identity");
});

test("repository_selection = all -> new repositories disabled", async () => {
  const s = await setup({ selection: "all", pages: [[repo(1, "acme/one")]] });
  await syncInstallation(7, s.deps);
  assert.equal(s.store.state.repos[0].enabled, false);
  assert.equal(s.store.state.installations[0].repositorySelection, "all");
});

test("removal and rename (matched by github_repo_id, enabled preserved)", async () => {
  const s = await setup({ pages: [[repo(1, "acme/one"), repo(2, "acme/two")]] });
  await syncInstallation(7, s.deps);
  const one = s.store.state.repos.find((r) => r.githubRepoId === 1)!;
  await s.store.setRepoEnabled(one.id, false);

  const s2 = await setup({ pages: [[repo(1, "acme/renamed")]] });
  s2.store.state.workspaces = s.store.state.workspaces;
  s2.store.state.installations = s.store.state.installations;
  s2.store.state.repos = s.store.state.repos;
  await syncInstallation(7, s2.deps);
  assert.equal(s2.store.state.repos.length, 1);
  assert.equal(s2.store.state.repos[0].id, one.id);
  assert.equal(s2.store.state.repos[0].githubRepo, "acme/renamed");
  assert.equal(s2.store.state.repos[0].enabled, false);
});

test("missing installation (404) -> deleted, repos removed, tokens evicted", async () => {
  const s = await setup({ pages: [[repo(1, "acme/one")]] });
  await syncInstallation(7, s.deps);
  const s2 = await setup({ pages: [], gone: true });
  s2.store.state.installations = s.store.state.installations;
  s2.store.state.repos = s.store.state.repos;
  assert.equal(await syncInstallation(7, s2.deps), "deleted");
  assert.equal(s2.store.state.installations[0].status, "deleted");
  assert.equal(s2.store.state.repos.length, 0);
  assert.deepEqual(s2.forgotten, [7]);
});

test("suspended installation -> status updated, tokens evicted", async () => {
  const s = await setup({ pages: [], suspended: true });
  await syncInstallation(7, s.deps);
  assert.equal(s.store.state.installations[0].status, "suspended");
  assert.deepEqual(s.forgotten, [7]);
});

test("name conflict with another installation: repo skipped, error recorded", async () => {
  const s = await setup({ pages: [[repo(1, "acme/one"), repo(3, "acme/taken")]] });
  const other = await s.store.upsertWorkspace("org_b", "bbb", "B");
  await s.store.linkInstallation(other, {
    installationId: 8, accountId: 2, accountLogin: "b", accountType: "User", repositorySelection: "selected",
    htmlUrl: "x", installedByUserId: "user_b", installedByGithubId: 2, installedByGithubLogin: "b",
  });
  await s.store.upsertRepo((await s.store.getInstallation(8))!, { githubRepoId: 99, githubRepo: "acme/taken", defaultBranch: "main", private: true }, true);
  await syncInstallation(7, s.deps);
  assert.deepEqual(s.store.state.repos.filter((r) => r.installationId === 7).map((r) => r.githubRepo), ["acme/one"]);
  assert.match(s.store.state.installations.find((i) => i.installationId === 7)!.lastSyncError ?? "", /acme\/taken/);
});

test("unknown installation in database -> no-op", async () => {
  const s = await setup({ pages: [] });
  assert.equal(await syncInstallation(12345, s.deps), "unknown");
  assert.equal(s.f.log.length, 0);
});

test("promoted BYO repo is ignored by subsequent installation syncs, renames, removals, and uninstalls", async () => {
  const s = await setup({ pages: [[repo(1, "acme/one"), repo(2, "acme/two")]] });
  assert.equal(await syncInstallation(7, s.deps), "synced");
  const one = s.store.state.repos.find((r) => r.githubRepoId === 1)!;
  const promoted = await s.store.promoteByoRepoToManaged({
    repoId: one.id,
    repoSlug: "one",
    storageOrg: "gitfacet-repos",
    storageInstallationId: 99,
    storageRepoName: "r-0123456789abcdefghjkmnpqrs",
    storageRepoId: 5001,
    defaultBranch: "main",
  });
  assert.ok(promoted);
  assert.equal(promoted.migratedFromGithubRepoId, 1);

  // GitHub installation still lists legacy repo id=1 (even after rename) alongside unmigrated repo id=2.
  const s2 = await setup({ pages: [[repo(1, "acme/one-renamed"), repo(2, "acme/two")]] });
  s2.store.state.workspaces = s.store.state.workspaces;
  s2.store.state.installations = s.store.state.installations;
  s2.store.state.repos = s.store.state.repos;
  assert.equal(await syncInstallation(7, s2.deps), "synced");
  assert.equal(s2.store.state.installations[0].lastSyncError, null);
  assert.equal(s2.store.state.repos.length, 2);
  assert.equal(s2.store.state.repos.filter((r) => r.storageProvider === "byo_github").length, 1);
  assert.equal(s2.store.state.repos.find((r) => r.id === one.id)?.storageProvider, "managed_github");
  assert.equal(s2.store.state.repos.find((r) => r.id === one.id)?.githubRepoId, 5001);

  // Removing the legacy repo from the BYO installation leaves the promoted managed repo intact.
  const s3 = await setup({ pages: [[repo(2, "acme/two")]] });
  s3.store.state.workspaces = s.store.state.workspaces;
  s3.store.state.installations = s.store.state.installations;
  s3.store.state.repos = s.store.state.repos;
  await syncInstallation(7, s3.deps);
  assert.equal(s3.store.state.repos.filter((r) => r.id === one.id).length, 1);

  // Uninstalling the BYO installation removes remaining BYO repos but preserves promoted managed repo.
  const s4 = await setup({ pages: [], gone: true });
  s4.store.state.workspaces = s.store.state.workspaces;
  s4.store.state.installations = s.store.state.installations;
  s4.store.state.repos = s.store.state.repos;
  assert.equal(await syncInstallation(7, s4.deps), "deleted");
  assert.deepEqual(
    s4.store.state.repos.map((r) => [r.id, r.storageProvider]),
    [[one.id, "managed_github"]],
  );
});

test("another workspace installation reporting a migrated BYO githubRepoId records conflict without inserting", async () => {
  const s = await setup({ pages: [[repo(1, "acme/one")]] });
  await syncInstallation(7, s.deps);
  const one = s.store.state.repos[0]!;
  await s.store.promoteByoRepoToManaged({
    repoId: one.id,
    repoSlug: "one",
    storageOrg: "gitfacet-repos",
    storageInstallationId: 99,
    storageRepoName: "r-0123456789abcdefghjkmnpqrs",
    storageRepoId: 5001,
    defaultBranch: "main",
  });

  const otherWs = await s.store.upsertWorkspace("org_other", "other", "Other");
  await s.store.linkInstallation(otherWs, {
    installationId: 8, accountId: 2, accountLogin: "other", accountType: "Organization", repositorySelection: "selected",
    htmlUrl: "x", installedByUserId: "user_b", installedByGithubId: 2, installedByGithubLogin: "b",
  });
  const sOther = await setup({ pages: [[repo(1, "acme/one")]] });
  sOther.store.state.workspaces = s.store.state.workspaces;
  sOther.store.state.installations = s.store.state.installations;
  sOther.store.state.repos = s.store.state.repos;
  // Re-wire fakeFetch for installation 8 using installation 7's pages shape by replacing route:
  const f8 = fakeFetch({
    "GET /app/installations/8": () => ({
      status: 200,
      body: { id: 8, account: { id: 2, login: "other", type: "Organization" }, repository_selection: "selected", html_url: "x", suspended_at: null },
    }),
    "GET /installation/repositories?per_page=100": () => ({
      status: 200,
      body: { total_count: 1, repositories: [repo(1, "acme/one")] },
    }),
  });
  await syncInstallation(8, {
    ...sOther.deps,
    client: createGitHubClient({ apiUrl: "https://api.test", webUrl: "https://web.test", fetch: f8 }),
  });
  assert.equal(s.store.state.repos.length, 1);
  assert.match(s.store.state.installations.find((i) => i.installationId === 8)!.lastSyncError ?? "", /acme\/one/);
});

test("a backup-only installation never discovers origins, even when GitHub adds a repo", async () => {
  const { store, deps, f } = await setup({ pages: [[repo(77, "acme/unrelated")]] });
  store.state.installations[0].backupOnly = true;
  assert.equal(await syncInstallation(7, deps), "synced");
  assert.deepEqual(store.state.repos, []);
  assert.equal(f.log.length, 1);
  assert.equal(f.log[0].path, "/app/installations/7");
});
