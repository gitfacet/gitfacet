import "server-only";
import { parsePrivateKey } from "@/lib/github-app";
import { InstallationMutationQueue, type StorageTokenProvider } from "@/lib/github-storage";
import { parseCiRunnerConfig } from "@/lib/github-ci-config";
import { ciBootstrapperWorkflow, createCiRunnerClient as createBaseCiRunnerClient, createCiRunnerTokenProvider, RunnerRepoNotFoundError, StaleCiPublicKeyError, verifyCiRunnerRepo, type CiPublicKey, type CiRunnerRepo, type CiRunnerTarget } from "@/lib/ci-runners";
import { githubApiUrl } from "./env";
import { appUrl } from "./auth";
import { gatewayUrl } from "./env";
import { query } from "./db";

export type { CiRunnerTarget };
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

export function createCiRunnerClient(input: { apiUrl?: string; fetch?: typeof fetch; tokens: StorageTokenProvider; queue?: InstallationMutationQueue; maxRetries?: number }) {
  return createBaseCiRunnerClient({ ...input, appUrl, gatewayUrl, audience: ciRunnerConfig().audience });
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
        verifyCiRunnerRepo(existing, target);
        return { ...existing, recovered: true };
      }
      const repo: Stored = { id: repos.size + 1, full_name: key, name: target.repoName, private: true, default_branch: "main", files: new Map(), variables: new Map(), key: { key_id: "key-1", public_key: Buffer.from(new Uint8Array(32)).toString("base64") }, secrets: new Map() };
      repos.set(key, repo);
      return repo;
    },
    async getRepo(target: CiRunnerTarget) { return get(target); },
    async provisionRunner(target: CiRunnerTarget, noSecret = false, declaredSecrets: readonly string[] = []) {
      const repo = await this.createPrivateRepo(target);
      const stored = get(target);
      const workflow = ciBootstrapperWorkflow({ noSecret, declaredSecrets, audience: ciRunnerConfig().audience });
      if (stored.files.size && (stored.files.size !== 1 || !stored.files.has(".github/workflows/gitfacet-run.yml"))) throw new Error("CI runner workflow tree verification failed");
      stored.files.set(".github/workflows/gitfacet-run.yml", workflow);
      stored.variables.set("GITFACET_CI_URL", appUrl());
      stored.variables.set("GITFACET_GATEWAY_URL", gatewayUrl());
      return repo;
    },
    async dispatchWorkflow(target: CiRunnerTarget, jobId: string) { if (!/^[0-9A-HJKMNP-TV-Z]{26}$/.test(jobId)) throw new Error("invalid CI job id"); const repo = get(target); repo.variables.set(`dispatch:${jobId}`, "main"); },
    async fetchRunLogs(_target: CiRunnerTarget, githubRunId: number, maxBytes = 16 * 1024 * 1024) { const body = Buffer.from(`CI run ${githubRunId} logs`); if (body.length > maxBytes) throw new Error("CI logs too large"); return new Uint8Array(body); },
    async publicKey(target: CiRunnerTarget) { return get(target).key; },
    async getPublicKey(target: CiRunnerTarget) { return get(target).key; },
    async rotatePublicKey(target: CiRunnerTarget) { const repo = get(target); const n = Number(repo.key.key_id.replace("key-", "")) + 1; repo.key = { key_id: `key-${n}`, public_key: Buffer.from(Array.from({ length: 32 }, (_, i) => (n + i) % 256)).toString("base64") }; return repo.key; },
    async listSecrets(target: CiRunnerTarget) { try { return [...get(target).secrets.keys()]; } catch { throw new RunnerRepoNotFoundError(); } },
    async listSecretNames(target: CiRunnerTarget) { return [...get(target).secrets.keys()]; },
    async putSecret(target: CiRunnerTarget, name: string, encryptedValue: string, keyId: string) { const repo = get(target); if (keyId !== repo.key.key_id) throw new StaleCiPublicKeyError(); repo.secrets.set(name, { encryptedValue, keyId }); },
    async deleteSecret(target: CiRunnerTarget, name: string) { get(target).secrets.delete(name); },
    async removeSecret(target: CiRunnerTarget, name: string) { get(target).secrets.delete(name); },
    async readWorkflow(target: CiRunnerTarget) { return get(target).files.get(".github/workflows/gitfacet-run.yml") || null; },
  };
}

function mockToken(token: string) { const expiry = new Date(Date.now() + 3_600_000).toISOString(); return { token: `mock-${token}`, expires_at: expiry, expiresAt: expiry }; }

export async function readCiInstallation(orgId: string) {
  const { rows: [row] } = await query<{ org: string | null; installation_id: string | null }>(
    "SELECT ci_runner_org AS org, ci_runner_installation_id AS installation_id FROM workspaces WHERE org_id=$1",
    [orgId],
  );
  if (!row) return undefined;
  return row.org && row.installation_id ? { org: row.org, installationId: Number(row.installation_id) } : null;
}
