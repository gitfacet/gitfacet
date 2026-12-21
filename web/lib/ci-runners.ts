import { sha256 } from "@noble/hashes/sha2.js";
import { createStorageTokenProvider, InstallationMutationQueue, request, StorageAlreadyExistsError, StorageValidationError, type StorageTokenProvider } from "./github-storage.ts";
import type { parsePrivateKey, FetchLike } from "./github-app.ts";
import { StaleCiPublicKeyError } from "./ci-secret-policy.ts";

export { StaleCiPublicKeyError };

export type CiRunnerTarget = { org: string; installationId: number; repoName: string };

export class RunnerRepoNotFoundError extends Error {
  constructor() {
    super("CI runner repository not found");
    this.name = "RunnerRepoNotFoundError";
  }
}

/** The opaque repository name used for a folder's secret runner. */
export function deriveSecretRunnerRepo(workspaceId: string, repoId: string, canonicalFolder: string): string {
  return deriveRunner("secret\0" + workspaceId + "\0" + repoId + "\0" + canonicalFolder);
}

/** The opaque repository name used for a repository job without secrets. */
export function deriveNoSecretRunnerRepo(workspaceId: string, repoId: string): string {
  return deriveRunner("nosecret\0" + workspaceId + "\0" + repoId);
}

export const deriveSecretRunnerName = deriveSecretRunnerRepo;
export const deriveNosecretRunnerRepo = deriveNoSecretRunnerRepo;

function deriveRunner(input: string): string {
  return `ci-${Array.from(sha256(new TextEncoder().encode(input)).slice(0, 12), (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

export function isCiRunnerRepoName(value: unknown): value is string {
  return typeof value === "string" && /^ci-[0-9a-f]{24}$/.test(value);
}

type CiTokenProviderInput = { appId: string; privateKey: string | (() => ReturnType<typeof parsePrivateKey>); apiUrl?: string; fetch?: FetchLike; now?: () => number; cacheMax?: number };

export function createCiRunnerTokenProvider(input: CiTokenProviderInput): StorageTokenProvider {
  return createStorageTokenProvider({
    appId: input.appId,
    privateKey: input.privateKey,
    apiUrl: input.apiUrl,
    fetch: input.fetch,
    now: input.now,
    cacheMax: input.cacheMax,
    validateRepoName: isCiRunnerRepoName,
    readPermissions: { contents: "read", secrets: "read", actions: "read", variables: "read", metadata: "read" },
    writePermissions: { contents: "write", workflows: "write", secrets: "write", actions: "write", variables: "write", metadata: "read" },
    repoAdminPermissions: { administration: "write", metadata: "read" },
    missingRepoError: () => new RunnerRepoNotFoundError(),
  });
}

export type CiRunnerRepo = {
  id: number;
  full_name: string;
  name: string;
  private: boolean;
  default_branch: string;
};
export type CiPublicKey = { key_id: string; key?: string; public_key: string };
export type CiSecretStatus = { name: string; configured: boolean };

const WORKFLOW_LINES = [
  "name: GitFacet CI",
  "",
  "on:",
  "  workflow_dispatch:",
  "    inputs:",
  "      job_id:",
  "        required: true",
  "        type: string",
  "",
  "permissions:",
  "  id-token: write",
  "",
  "env:",
  "  GITFACET_CI_URL: ${{ vars.GITFACET_CI_URL }}",
  "  GITFACET_GATEWAY_URL: ${{ vars.GITFACET_GATEWAY_URL }}",
  "",
  "jobs:",
  "  run:",
  "    runs-on: ubuntu-latest",
  "    steps:",
  "      - name: Claim job",
  "        id: claim",
  "        shell: bash",
  "        env:",
  "          JOB_ID: ${{ inputs.job_id }}",
  "        run: |",
  "          set -euo pipefail",
  "          claim_json=$(curl --fail-with-body --silent --show-error -H \"Authorization: bearer ${ACTIONS_ID_TOKEN_REQUEST_TOKEN}\" \"${ACTIONS_ID_TOKEN_REQUEST_URL}&audience=gitfacet-ci\")",
  "          response=$(curl --fail-with-body --silent --show-error -X POST -H \"Content-Type: application/json\" -d \"{\\\"job_id\\\":\\\"${JOB_ID}\\\",\\\"oidc_token\\\":${claim_json}}\" \"${GITFACET_CI_URL}/api/internal/ci/claim\")",
  "          token=$(jq -er '.token' <<<\"${response}\")",
  "          callback_token=$(jq -er '.callback_token' <<<\"${response}\")",
  "          head_sha=$(jq -er '.head_sha' <<<\"${response}\")",
  "          timeout_minutes=$(jq -er '.timeout_minutes' <<<\"${response}\")",
  "          commands_b64=$(jq -er '.commands_b64' <<<\"${response}\")",
  "          allowlist_json=$(jq -ec '.allowlist_json // []' <<<\"${response}\")",
  "          echo \"::add-mask::${token}\"",
  "          echo \"::add-mask::${callback_token}\"",
  "          {",
  "            echo \"token=${token}\"",
  "            echo \"head_sha=${head_sha}\"",
  "            echo \"timeout_minutes=${timeout_minutes}\"",
  "            echo \"callback_token=${callback_token}\"",
  "            echo \"commands_b64=${commands_b64}\"",
  "            echo \"allowlist_json=${allowlist_json}\"",
  "          } >> \"${GITHUB_OUTPUT}\"",
  "          while IFS= read -r name; do",
  "            value=$(jq -er --arg name \"${name}\" '.secrets[$name] // empty' <<<\"${response}\")",
  "            printf -v \"${name}\" '%s' \"${value}\"",
  "            export \"${name}\"",
  "            { echo \"${name}<<GITFACET_SECRET_EOF\"; echo \"${value}\"; echo GITFACET_SECRET_EOF; } >> \"${GITHUB_ENV}\"",
  "          done < <(jq -er '.[]' <<<\"${allowlist_json}\")",
  "      - name: Execute pinned commands",
  "        shell: bash",
  "        env:",
  "          GITFACET_TOKEN: ${{ steps.claim.outputs.token }}",
  "          GITFACET_ALLOWLIST: ${{ steps.claim.outputs.allowlist_json }}",
  "        run: |",
  "          set -euo pipefail",
  "          declare -A allowed_secrets=()",
  "          while IFS= read -r name; do allowed_secrets[\"${name}\"]=1; done < <(jq -er '.[]' <<<\"${GITFACET_ALLOWLIST}\")",
  "          while IFS='=' read -r env_name _; do",
  "            case \"${env_name}\" in GITHUB_*|RUNNER_*|CI|HOME|PATH|PWD|OLDPWD|SHLVL|GITFACET_TOKEN|GITFACET_ALLOWLIST|GITFACET_CI_URL|GITFACET_GATEWAY_URL) ;; *) if [[ -z \"${allowed_secrets[${env_name}]+x}\" ]]; then unset \"${env_name}\"; fi ;; esac",
  "          done < <(env)",
  "          git clone --no-checkout \"${GITFACET_GATEWAY_URL}\" source",
  "          cd source",
  "          git checkout --detach \"${{ steps.claim.outputs.head_sha }}\"",
  "          commands=$(printf '%s' \"${{ steps.claim.outputs.commands_b64 }}\" | base64 --decode)",
  "          timeout \"${{ steps.claim.outputs.timeout_minutes }}m\" bash -c \"${commands}\"",
  "      - name: Report completion",
  "        if: always()",
  "        shell: bash",
  "        run: |",
  "          curl --fail-with-body --silent --show-error -X POST -H \"Authorization: Bearer ${{ steps.claim.outputs.callback_token }}\" -H 'Content-Type: application/json' -d '{\"conclusion\":\"${{ job.status }}\"}' \"${GITFACET_CI_URL}/api/internal/ci/callback\"",
];

export function ciBootstrapperWorkflow(input: { ciUrl?: string; gatewayUrl?: string; noSecret?: boolean } = {}): string {
  void input;
  let workflow = WORKFLOW_LINES.join("\n");
  if (input.noSecret) {
    workflow = workflow.replace("name: GitFacet CI", "name: GitFacet CI\n# actions/cache is intentionally disabled for no-secret jobs");
    workflow = workflow.replace("    runs-on: ubuntu-latest", "    runs-on: ubuntu-latest\n    env:\n      ACTIONS_CACHE_URL: ''\n      ACTIONS_RUNTIME_URL: ''");
  }
  return workflow;
}

export const CI_BOOTSTRAPPER = ciBootstrapperWorkflow();
export const CI_NO_SECRET_BOOTSTRAPPER = ciBootstrapperWorkflow({ noSecret: true });

export function verifyCiRunnerRepo(repo: CiRunnerRepo, target: CiRunnerTarget): CiRunnerRepo {
  if (!repo.private || repo.full_name.toLowerCase() !== `${target.org}/${target.repoName}`.toLowerCase() || repo.name !== target.repoName || repo.default_branch !== "main") throw new Error("CI runner repository verification failed");
  return repo;
}

export function createCiRunnerClient(input: { apiUrl?: string; fetch?: typeof fetch; tokens: StorageTokenProvider; queue?: InstallationMutationQueue; maxRetries?: number; appUrl?: () => string; gatewayUrl?: () => string }) {
  const api = (input.apiUrl || "https://api.github.com").replace(/\/$/, "");
  const fetcher = input.fetch || fetch;
  const queue = input.queue || new InstallationMutationQueue();
  const opts = { maxRetries: input.maxRetries ?? 4 };
  const headers = (token: string) => ({ Accept: "application/vnd.github+json", Authorization: `token ${token}`, "Content-Type": "application/json", "X-GitHub-Api-Version": "2022-11-28" });
  const path = (org: string, repo: string) => `${api}/repos/${encodeURIComponent(org)}/${encodeURIComponent(repo)}`;
  async function getRepo(target: CiRunnerTarget): Promise<CiRunnerRepo> {
    const token = await input.tokens.repoReadToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const response = await request(fetcher, path(target.org, target.repoName), { headers: headers(token.token) }, opts);
    return verifyCiRunnerRepo(await response.json() as CiRunnerRepo, target);
  }
  async function createPrivateRepo(target: CiRunnerTarget): Promise<CiRunnerRepo & { recovered?: boolean }> {
    const token = await input.tokens.adminProvisionToken(target.installationId);
    try {
      const response = await queue.run(target.installationId, () => request(fetcher, `${api}/orgs/${encodeURIComponent(target.org)}/repos`, { method: "POST", headers: headers(token.token), body: JSON.stringify({ name: target.repoName, private: true, auto_init: false, has_issues: false, has_projects: false, has_wiki: false }) }, opts));
      return verifyCiRunnerRepo(await response.json() as CiRunnerRepo, target);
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
    if (input.appUrl) await putVariable(target, "GITFACET_CI_URL", input.appUrl());
    if (input.gatewayUrl) await putVariable(target, "GITFACET_GATEWAY_URL", input.gatewayUrl());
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
    try {
      await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/actions/secrets/${encodeURIComponent(name)}`, { method: "PUT", headers: headers(token.token), body: JSON.stringify({ encrypted_value: encryptedValue, key_id: keyId }) }, opts));
    } catch (error) {
      if (error instanceof StorageValidationError) {
        const current = await publicKey(target).catch(() => null);
        if (current && current.key_id !== keyId) throw new StaleCiPublicKeyError();
      }
      throw error;
    }
  }
  async function deleteSecret(target: CiRunnerTarget, name: string): Promise<void> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/actions/secrets/${encodeURIComponent(name)}`, { method: "DELETE", headers: headers(token.token) }, opts));
  }
  return { createPrivateRepo, getRepo, provisionRunner, publicKey, getPublicKey: publicKey, listSecrets, listSecretNames: listSecrets, putSecret, setSecret: putSecret, deleteSecret, removeSecret: deleteSecret };
}
