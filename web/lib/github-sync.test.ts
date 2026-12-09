// syncInstallation (§4.3.6) : ajout, retrait, renommage, installation disparue, pagination, `enabled`.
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

test("ajout sur plusieurs pages ; enabled = true quand l'installation porte sur des dépôts choisis", async () => {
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
  assert.ok(s.f.log.every((l) => !l.path.startsWith("/user")), "jamais l'identité d'un utilisateur");
});

test("repository_selection = all → nouveaux dépôts désactivés", async () => {
  const s = await setup({ selection: "all", pages: [[repo(1, "acme/one")]] });
  await syncInstallation(7, s.deps);
  assert.equal(s.store.state.repos[0].enabled, false);
  assert.equal(s.store.state.installations[0].repositorySelection, "all");
});

test("retrait et renommage (reconnu par github_repo_id, enabled conservé)", async () => {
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

test("installation disparue (404) → deleted, dépôts supprimés, jetons oubliés", async () => {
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

test("installation suspendue → statut mis à jour, jetons oubliés", async () => {
  const s = await setup({ pages: [], suspended: true });
  await syncInstallation(7, s.deps);
  assert.equal(s.store.state.installations[0].status, "suspended");
  assert.deepEqual(s.forgotten, [7]);
});

test("conflit de nom avec une autre installation : dépôt sauté, incident noté", async () => {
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

test("installation inconnue en base → rien", async () => {
  const s = await setup({ pages: [] });
  assert.equal(await syncInstallation(12345, s.deps), "unknown");
  assert.equal(s.f.log.length, 0);
});
