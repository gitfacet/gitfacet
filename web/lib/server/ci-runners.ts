import "server-only";
import { parsePrivateKey } from "@/lib/github-app";
import { InstallationMutationQueue, request, StorageAlreadyExistsError, type StorageTokenProvider } from "@/lib/github-storage";
import { parseCiRunnerConfig } from "@/lib/github-ci-config";
import { ciBootstrapperWorkflow, createCiRunnerTokenProvider, RunnerRepoNotFoundError, type CiPublicKey, type CiRunnerRepo } from "@/lib/ci-runners";
import { githubApiUrl } from "./env";
import { appUrl } from "./auth";
import { gatewayUrl } from "./env";
import { query } from "./db";

export type CiRunnerTarget = { org: string; installationId: number; repoName: string };
export async function recordCiRunnerRepo(repoId: string, target: CiRunnerTarget): Promise<void> {
  await query(
    "INSERT INTO ci_runner_repos (repo_id, runner_repo, runner_org, installation_id) VALUES ($1, $2, $3, $4) ON CONFLICT (repo_id, runner_repo) DO UPDATE SET runner_org = EXCLUDED.runner_org, installation_id = EXCLUDED.installation_id",
    [repoId, target.repoName, target.org, String(target.installationId)],
  );
}
type Backend = ReturnType<typeof createMockCiRunnerBackend> | ReturnType<typeof createCiRunnerClient>;
let cached: Backend | null = null;
let tokenCache: StorageTokenProvider | null = null;
let mock: ReturnType<typeof createMockCiRunnerBackend> | null = null;

export function ciRunnerConfig() { return parseCiRunnerConfig(process.env); }

export function ciRunnerTokens(): StorageTokenProvider {
  if (tokenCache) return tokenCache;
  const cfg = ciRunnerConfig();
  if (cfg.mode === "disabled") throw new Error("CI runners are disabled");
  if (cfg.mode === "mock") {
    mock ??= createMockCiRunnerBackend();
    tokenCache = mock.tokens;
    return tokenCache;
  }
  tokenCache = createCiRunnerTokenProvider({ appId: cfg.appId!, privateKey: () => parsePrivateKey(cfg.privateKey!), apiUrl: githubApiUrl(), fetch });
  return tokenCache;
}

export function ciRunnerClient(): Backend {
  if (cached) return cached;
  const cfg = ciRunnerConfig();
  if (cfg.mode === "mock") {
    mock ??= createMockCiRunnerBackend();
    cached = mock;
  } else if (cfg.mode === "github") {
    cached = createCiRunnerClient({ apiUrl: githubApiUrl(), tokens: ciRunnerTokens(), queue: new InstallationMutationQueue({ concurrency: cfg.mutationConcurrency, minIntervalMs: cfg.mutationMinIntervalMs }), maxRetries: cfg.maxRetries });
  } else throw new Error("CI runners are disabled");
  return cached;
}

function safeRepo(repo: CiRunnerRepo, target: CiRunnerTarget): CiRunnerRepo {
  if (!repo.private || repo.full_name.toLowerCase() !== `${target.org}/${target.repoName}`.toLowerCase() || repo.name !== target.repoName || repo.default_branch !== "main") throw new Error("CI runner repository verification failed");
  return repo;
}

export function createCiRunnerClient(input: { apiUrl?: string; fetch?: typeof fetch; tokens: StorageTokenProvider; queue?: InstallationMutationQueue; maxRetries?: number }) {
  const api = (input.apiUrl || "https://api.github.com").replace(/\/$/, "");
  const fetcher = input.fetch || fetch;
  const queue = input.queue || new InstallationMutationQueue();
  const opts = { maxRetries: input.maxRetries ?? 4 };
  const headers = (token: string) => ({ Accept: "application/vnd.github+json", Authorization: `token ${token}`, "Content-Type": "application/json", "X-GitHub-Api-Version": "2022-11-28" });
  const path = (org: string, repo: string) => `${api}/repos/${encodeURIComponent(org)}/${encodeURIComponent(repo)}`;
  async function getRepo(target: CiRunnerTarget): Promise<CiRunnerRepo> {
    const token = await input.tokens.repoReadToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const response = await request(fetcher, path(target.org, target.repoName), { headers: headers(token.token) }, opts);
    return safeRepo(await response.json() as CiRunnerRepo, target);
  }
  async function createPrivateRepo(target: CiRunnerTarget): Promise<CiRunnerRepo & { recovered?: boolean }> {
    const token = await input.tokens.adminProvisionToken(target.installationId);
    try {
      const response = await queue.run(target.installationId, () => request(fetcher, `${api}/orgs/${encodeURIComponent(target.org)}/repos`, { method: "POST", headers: headers(token.token), body: JSON.stringify({ name: target.repoName, private: true, auto_init: false, has_issues: false, has_projects: false, has_wiki: false }) }, opts));
      return safeRepo(await response.json() as CiRunnerRepo, target);
    } catch (error) {
      if (error instanceof StorageAlreadyExistsError) return { ...(await getRepo(target)), recovered: true };
      throw error;
    }
  }
  async function putWorkflow(target: CiRunnerTarget, noSecret = false): Promise<void> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const body = { message: "Initialize CI runner", content: Buffer.from(ciBootstrapperWorkflow({ noSecret })).toString("base64"), branch: "main" };
    await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/contents/.github/workflows/gitfacet-run.yml`, { method: "PUT", headers: headers(token.token), body: JSON.stringify(body) }, opts));
  }
  async function putVariable(target: CiRunnerTarget, name: string, value: string): Promise<void> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    try {
      await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/actions/variables`, { method: "POST", headers: headers(token.token), body: JSON.stringify({ name, value }) }, opts));
    } catch (error) {
      const status = (error as { status?: unknown }).status;
      if (!(error instanceof StorageAlreadyExistsError) && status !== 409) throw error;
      await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/actions/variables/${encodeURIComponent(name)}`, { method: "PATCH", headers: headers(token.token), body: JSON.stringify({ name, value }) }, opts));
    }
  }
  async function provisionRunner(target: CiRunnerTarget, noSecret = false): Promise<CiRunnerRepo> {
    const repo = await createPrivateRepo(target);
    const readToken = (await input.tokens.repoReadToken({ installationId: target.installationId, storageRepoName: target.repoName })).token;
    const existing = await fetcher(`${path(target.org, target.repoName)}/contents/.github/workflows/gitfacet-run.yml?ref=main`, { headers: headers(readToken) });
    if (existing.status === 404) await putWorkflow(target, noSecret);
    else if (!existing.ok) throw new Error("CI runner workflow verification failed");
    else {
      const body = await existing.json() as { content?: string; encoding?: string };
      const expected = ciBootstrapperWorkflow({ noSecret });
      if (body.encoding !== "base64" || !body.content || Buffer.from(body.content.replace(/\s+/g, ""), "base64").toString("utf8") !== expected) throw new Error("CI runner workflow verification failed");
      const tree = await request(fetcher, `${path(target.org, target.repoName)}/git/trees/main?recursive=1`, { headers: headers(readToken) }, opts);
      const entries = ((await tree.json()) as { tree?: { path?: string; type?: string }[] }).tree || [];
      if (entries.filter((entry) => entry.type === "blob").length !== 1 || entries.some((entry) => entry.type === "blob" && entry.path !== ".github/workflows/gitfacet-run.yml")) throw new Error("CI runner workflow tree verification failed");
    }
    await putVariable(target, "GITFACET_CI_URL", appUrl());
    await putVariable(target, "GITFACET_GATEWAY_URL", gatewayUrl());
    return repo;
  }
  async function publicKey(target: CiRunnerTarget): Promise<CiPublicKey> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const response = await request(fetcher, `${path(target.org, target.repoName)}/actions/secrets/public-key`, { headers: headers(token.token) }, opts);
    const key = await response.json() as CiPublicKey;
    if (!key.key_id || !(key.public_key || key.key)) throw new Error("invalid CI public key response");
    return { key_id: String(key.key_id), public_key: String(key.public_key || key.key) };
  }
  async function listSecrets(target: CiRunnerTarget): Promise<string[]> {
    const token = await input.tokens.repoReadToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const names: string[] = [];
    for (let page = 1; page <= 10; page++) {
      let response: Response;
      try { response = await request(fetcher, `${path(target.org, target.repoName)}/actions/secrets?per_page=100&page=${page}`, { headers: headers(token.token) }, opts); }
      catch (error) { if ((error as { status?: unknown }).status === 404) throw new RunnerRepoNotFoundError(); throw error; }
      const body = await response.json() as { secrets?: { name?: string }[]; total_count?: number };
      for (const secret of body.secrets || []) if (typeof secret.name === "string") names.push(secret.name);
      if ((body.secrets || []).length < 100) break;
    }
    return names;
  }
  async function putSecret(target: CiRunnerTarget, name: string, encryptedValue: string, keyId: string): Promise<void> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/actions/secrets/${encodeURIComponent(name)}`, { method: "PUT", headers: headers(token.token), body: JSON.stringify({ encrypted_value: encryptedValue, key_id: keyId }) }, opts));
  }
  async function deleteSecret(target: CiRunnerTarget, name: string): Promise<void> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/actions/secrets/${encodeURIComponent(name)}`, { method: "DELETE", headers: headers(token.token) }, opts));
  }
  return { createPrivateRepo, getRepo, provisionRunner, publicKey, getPublicKey: publicKey, listSecrets, listSecretNames: listSecrets, putSecret, setSecret: putSecret, deleteSecret, removeSecret: deleteSecret };
}

export function createMockCiRunnerBackend() {
  type Stored = CiRunnerRepo & { files: Map<string, string>; variables: Map<string, string>; key: CiPublicKey; secrets: Map<string, { encryptedValue: string; keyId: string }> };
  const repos = new Map<string, Stored>();
  const tokens: StorageTokenProvider = {
    async repoWriteToken(t) { return mockToken(`write-${t.installationId}-${t.storageRepoName}`); },
    async repoReadToken(t) { return mockToken(`read-${t.installationId}-${t.storageRepoName}`); },
    async repoAdminToken(t) { return mockToken(`admin-${t.installationId}-${t.storageRepoName}`); },
    async adminProvisionToken(id) { return mockToken(`provision-${id}`); },
  };
  function get(target: CiRunnerTarget): Stored {
    const repo = repos.get(`${target.org}/${target.repoName}`);
    if (!repo) throw new Error("CI runner repository missing");
    return repo;
  }
  return {
    tokens,
    repos,
    async createPrivateRepo(target: CiRunnerTarget) {
      const key = `${target.org}/${target.repoName}`;
      const existing = repos.get(key);
      if (existing) {
        safeRepo(existing, target);
        return { ...existing, recovered: true };
      }
      const repo: Stored = { id: repos.size + 1, full_name: key, name: target.repoName, private: true, default_branch: "main", files: new Map(), variables: new Map(), key: { key_id: "key-1", public_key: Buffer.from(new Uint8Array(32)).toString("base64") }, secrets: new Map() };
      repos.set(key, repo);
      return repo;
    },
    async getRepo(target: CiRunnerTarget) { return get(target); },
    async provisionRunner(target: CiRunnerTarget, noSecret = false) {
      const repo = await this.createPrivateRepo(target);
      const stored = get(target);
      const workflow = ciBootstrapperWorkflow({ noSecret });
      if (stored.files.size === 0) stored.files.set(".github/workflows/gitfacet-run.yml", workflow);
      if (stored.files.size !== 1 || !stored.files.has(".github/workflows/gitfacet-run.yml") || stored.files.get(".github/workflows/gitfacet-run.yml") !== workflow) throw new Error("CI runner workflow tree verification failed");
      stored.variables.set("GITFACET_CI_URL", appUrl());
      stored.variables.set("GITFACET_GATEWAY_URL", gatewayUrl());
      return repo;
    },
    async publicKey(target: CiRunnerTarget) { return get(target).key; },
    async getPublicKey(target: CiRunnerTarget) { return get(target).key; },
    async rotatePublicKey(target: CiRunnerTarget) { const repo = get(target); const n = Number(repo.key.key_id.replace("key-", "")) + 1; repo.key = { key_id: `key-${n}`, public_key: Buffer.from(Array.from({ length: 32 }, (_, i) => (n + i) % 256)).toString("base64") }; return repo.key; },
    async listSecrets(target: CiRunnerTarget) { try { return [...get(target).secrets.keys()]; } catch { throw new RunnerRepoNotFoundError(); } },
    async listSecretNames(target: CiRunnerTarget) { return [...get(target).secrets.keys()]; },
    async putSecret(target: CiRunnerTarget, name: string, encryptedValue: string, keyId: string) { const repo = get(target); if (keyId !== repo.key.key_id) throw new Error("stale CI public key"); repo.secrets.set(name, { encryptedValue, keyId }); },
    async deleteSecret(target: CiRunnerTarget, name: string) { get(target).secrets.delete(name); },
    async removeSecret(target: CiRunnerTarget, name: string) { get(target).secrets.delete(name); },
    async readWorkflow(target: CiRunnerTarget) { return get(target).files.get(".github/workflows/gitfacet-run.yml") || null; },
  };
}

function mockToken(token: string) { const expiry = new Date(Date.now() + 3_600_000).toISOString(); return { token: `mock-${token}`, expires_at: expiry, expiresAt: expiry }; }
