import { sha256 } from "@noble/hashes/sha2.js";
import { createStorageTokenProvider, InstallationMutationQueue, request, StorageAlreadyExistsError, StorageValidationError, type StorageTokenProvider } from "./github-storage.ts";
import type { parsePrivateKey, FetchLike } from "./github-app.ts";
import { StaleCiPublicKeyError, validSecretName, SECRET_QUOTA } from "./ci-secret-policy.ts";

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
    readPermissions: { contents: "read", secrets: "read", actions: "read", actions_variables: "read", metadata: "read" },
    writePermissions: { contents: "write", workflows: "write", secrets: "write", actions: "write", actions_variables: "write", metadata: "read" },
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

type WorkflowOptions = { ciUrl?: string; gatewayUrl?: string; noSecret?: boolean; declaredSecrets?: readonly string[]; audience?: string };

export function ciBootstrapperWorkflow(input: WorkflowOptions = {}): string {
  const names = [...new Set(input.declaredSecrets ?? [])].sort();
  if (names.length > SECRET_QUOTA || !names.every(validSecretName)) throw new Error("invalid CI secret declarations");
  const bindings = input.noSecret ? [] : names;
  const audience = encodeURIComponent(input.audience ?? "gitfacet-ci");
  return [
    `# gitfacet-ci-bootstrapper: v2${input.noSecret ? "-nosecret" : ""}`,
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
    ...(input.noSecret ? ["    env:", "      ACTIONS_CACHE_URL: ''", "      ACTIONS_RUNTIME_URL: ''"] : []),
    "    steps:",
    "      - name: Claim job",
    "        id: claim",
    "        shell: bash",
    "        env:",
    "          JOB_ID: ${{ inputs.job_id }}",
    ...bindings.map((name) => `          GFCT_SECRET_${name}: \${{ secrets.${name} }}`),
    "        run: |",
    "          set -euo pipefail",
    "          claim_json=$(curl --fail-with-body --silent --show-error -H \"Authorization: bearer ${ACTIONS_ID_TOKEN_REQUEST_TOKEN}\" \"${ACTIONS_ID_TOKEN_REQUEST_URL}&audience=" + audience + "\")",
    "          oidc_token=$(jq -er '.value' <<<\"${claim_json}\")",
    "          response=$(curl --fail-with-body --silent --show-error -X POST -H \"Content-Type: application/json\" -d \"$(jq -nc --arg job_id \"${JOB_ID}\" --arg oidc_token \"${oidc_token}\" '{job_id:$job_id,oidc_token:$oidc_token}')\" \"${GITFACET_CI_URL}/api/internal/ci/claim\")",
    "          token=$(jq -er '.token' <<<\"${response}\")",
    "          callback_token=$(jq -er '.callback_token' <<<\"${response}\")",
    "          head_sha=$(jq -er '.head_sha' <<<\"${response}\")",
    "          timeout_minutes=$(jq -er '.timeout_minutes' <<<\"${response}\")",
    "          commands_b64=$(jq -er '.commands_b64' <<<\"${response}\")",
    `          allowlist_json=$(jq -ec --argjson declared '${JSON.stringify(bindings)}' '[.allowlist_json[]? | strings | select(. as $name | $declared | index($name))]' <<<"\${response}")`,
    "          clone_url=$(jq -er '.clone_url' <<<\"${response}\")",
    "          echo \"::add-mask::${token}\"",
    "          echo \"::add-mask::${callback_token}\"",
    "          {",
    "            echo \"token=${token}\"",
    "            echo \"head_sha=${head_sha}\"",
    "            echo \"timeout_minutes=${timeout_minutes}\"",
    "            echo \"callback_token=${callback_token}\"",
    "            echo \"commands_b64=${commands_b64}\"",
    "            echo \"allowlist_json=${allowlist_json}\"",
    "            echo \"clone_url=${clone_url}\"",
    "          } >> \"${GITHUB_OUTPUT}\"",
    ...(bindings.length ? [
      "          while IFS= read -r name; do",
      "            binding=\"GFCT_SECRET_${name}\"",
      "            value=${!binding-}",
      "            while IFS= read -r line; do",
      "              [[ -n \"${line}\" ]] || continue",
      "              line=${line//'%'/'%25'}",
      "              printf '::add-mask::%s\\n' \"${line//$'\\r'/'%0D'}\"",
      "            done <<<\"${value}\"",
      "            delim=\"GITFACET_EOF_$(openssl rand -hex 16)\"",
      "            { echo \"${name}<<${delim}\"; printf '%s\\n' \"${value}\"; echo \"${delim}\"; } >> \"${GITHUB_ENV}\"",
      "          done < <(jq -r '.[]' <<<\"${allowlist_json}\")",
      "          unset \"${!GFCT_SECRET_@}\" value line binding delim",
    ] : []),
    "      - name: Execute pinned commands",
    "        shell: bash",
    "        env:",
    "          GITFACET_TOKEN: ${{ steps.claim.outputs.token }}",
    "          CLONE_URL: ${{ steps.claim.outputs.clone_url }}",
    "          GITFACET_ALLOWLIST: ${{ steps.claim.outputs.allowlist_json }}",
    "        run: |",
    "          set -euo pipefail",
    "          auth=$(printf 'gfct:%s' \"${GITFACET_TOKEN}\" | base64 -w0)",
    "          echo \"::add-mask::${auth}\"",
    "          git init source && cd source && git -c http.extraHeader=\"Authorization: Basic ${auth}\" fetch --depth=1 \"${CLONE_URL}\" HEAD && git checkout --detach FETCH_HEAD || exit 1",
    "          declare -A allowed_secrets=()",
    "          while IFS= read -r name; do allowed_secrets[\"${name}\"]=1; done < <(jq -r '.[]' <<<\"${GITFACET_ALLOWLIST}\")",
    "          unset GITFACET_TOKEN auth",
    "          while IFS= read -r env_name; do",
    "            case \"${env_name}\" in HOME|PATH|PWD|OLDPWD|SHLVL|CI) continue ;; esac",
    "            if [[ -z \"${allowed_secrets[${env_name}]+x}\" ]]; then unset \"${env_name}\" 2>/dev/null || true; fi",
    "          done < <(compgen -e)",
    "          commands=$(printf '%s' \"${{ steps.claim.outputs.commands_b64 }}\" | base64 --decode)",
    "          timeout \"${{ steps.claim.outputs.timeout_minutes }}m\" bash -euo pipefail -c \"${commands}\"",
    "      - name: Report completion",
    "        if: always()",
    "        shell: bash",
    "        env:",
    "          JOB_STATUS: ${{ job.status }}",
    "          CALLBACK_TOKEN: ${{ steps.claim.outputs.callback_token }}",
    "        run: |",
    "          curl --fail-with-body --silent --show-error -X POST -H \"Authorization: Bearer ${CALLBACK_TOKEN}\" -H 'Content-Type: application/json' -d \"$(jq -nc --arg c \"${JOB_STATUS}\" '{conclusion:$c}')\" \"${GITFACET_CI_URL}/api/internal/ci/callback\"",
  ].join("\n");
}

export const CI_BOOTSTRAPPER = ciBootstrapperWorkflow();
export const CI_NO_SECRET_BOOTSTRAPPER = ciBootstrapperWorkflow({ noSecret: true });

export function verifyCiRunnerRepo(repo: CiRunnerRepo, target: CiRunnerTarget): CiRunnerRepo {
  if (!repo.private || repo.full_name.toLowerCase() !== `${target.org}/${target.repoName}`.toLowerCase() || repo.name !== target.repoName || repo.default_branch !== "main") throw new Error("CI runner repository verification failed");
  return repo;
}

export function createCiRunnerClient(input: { apiUrl?: string; fetch?: typeof fetch; tokens: StorageTokenProvider; queue?: InstallationMutationQueue; maxRetries?: number; appUrl?: () => string; gatewayUrl?: () => string; audience?: string }) {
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
  async function putWorkflow(target: CiRunnerTarget, expected: string, sha?: string): Promise<void> {
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const body = { message: "Sync GitFacet CI bootstrapper", content: Buffer.from(expected).toString("base64"), branch: "main", sha };
    await queue.run(target.installationId, () => request(fetcher, `${path(target.org, target.repoName)}/contents/.github/workflows/gitfacet-run.yml`, { method: "PUT", headers: headers(token.token), body: JSON.stringify(body) }, opts));
  }
  async function dispatchWorkflow(target: CiRunnerTarget, jobId: string): Promise<void> {
    if (!/^[0-9A-HJKMNP-TV-Z]{26}$/.test(jobId)) throw new Error("invalid CI job id");
    const token = await input.tokens.repoWriteToken({ installationId: target.installationId, storageRepoName: target.repoName });
    // GitHub indexes new or updated workflows asynchronously.
    for (let attempt = 0; ; attempt++) {
      try {
        const response = await request(fetcher, `${path(target.org, target.repoName)}/actions/workflows/gitfacet-run.yml/dispatches`, { method: "POST", headers: headers(token.token), body: JSON.stringify({ ref: "main", inputs: { job_id: jobId } }) }, opts);
        if (response.status !== 204) throw new Error("CI workflow dispatch failed");
        return;
      } catch (error) {
        if ((error as { status?: number }).status !== 404 || attempt >= 3) throw error;
        await new Promise((resolve) => setTimeout(resolve, 250 * 2 ** attempt));
      }
    }
  }
  async function fetchRunLogs(target: CiRunnerTarget, githubRunId: number, maxBytes = 16 * 1024 * 1024): Promise<Uint8Array> {
    if (!Number.isSafeInteger(githubRunId) || githubRunId <= 0) throw new Error("invalid GitHub run id");
    const token = await input.tokens.repoReadToken({ installationId: target.installationId, storageRepoName: target.repoName });
    const response = await request(fetcher, `${path(target.org, target.repoName)}/actions/runs/${githubRunId}/logs`, { headers: headers(token.token) }, opts);
    const reader = response.body?.getReader();
    if (!reader) { const data = new Uint8Array(await response.arrayBuffer()); if (data.length > maxBytes) throw new Error("CI logs too large"); return data; }
    const chunks: Uint8Array[] = []; let total = 0;
    while (true) { const next = await reader.read(); if (next.done) break; total += next.value.byteLength; if (total > maxBytes) { await reader.cancel(); throw new Error("CI logs too large"); } chunks.push(next.value); }
    const out = new Uint8Array(total); let offset = 0; for (const chunk of chunks) { out.set(chunk, offset); offset += chunk.byteLength; } return out;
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
  async function provisionRunner(target: CiRunnerTarget, noSecret = false, declaredSecrets: readonly string[] = []): Promise<CiRunnerRepo> {
    const expected = ciBootstrapperWorkflow({ noSecret, declaredSecrets, audience: input.audience });
    const repo = await createPrivateRepo(target);
    const readToken = (await input.tokens.repoReadToken({ installationId: target.installationId, storageRepoName: target.repoName })).token;
    const existing = await fetcher(`${path(target.org, target.repoName)}/contents/.github/workflows/gitfacet-run.yml?ref=main`, { headers: headers(readToken), signal: AbortSignal.timeout(5000) });
    if (existing.status === 404) {
      // A recovered repository might have foreign files but no bootstrapper.
      if (repo.recovered) {
        const tree = await fetcher(`${path(target.org, target.repoName)}/git/trees/main?recursive=1`, { headers: headers(readToken), signal: AbortSignal.timeout(5000) });
        if (tree.status !== 409) throw new Error("CI runner workflow tree verification failed");
      }
      await putWorkflow(target, expected);
    } else if (existing.status === 200) {
      const tree = await request(fetcher, `${path(target.org, target.repoName)}/git/trees/main?recursive=1`, { headers: headers(readToken) }, opts);
      const { tree: entries, truncated } = await tree.json() as { tree?: { path: string; type: string; mode?: string; sha?: string }[]; truncated?: boolean };
      const files = entries?.filter((entry) => entry.type !== "tree");
      if (truncated || !files || files.length !== 1 || files[0].type !== "blob" ||
          files[0].path !== ".github/workflows/gitfacet-run.yml" || files[0].mode === "120000" ||
          entries?.some((entry) => entry.type === "tree" && ![".github", ".github/workflows"].includes(entry.path))) {
        throw new Error("CI runner workflow tree verification failed");
      }
      const body = await existing.json() as { content?: string; encoding?: string; sha?: string };
      if (body.encoding !== "base64" || typeof body.content !== "string" || !body.sha || (files[0].sha && files[0].sha !== body.sha)) {
        throw new Error("CI runner workflow verification failed");
      }
      if (!Buffer.from(body.content, "base64").equals(Buffer.from(expected))) await putWorkflow(target, expected, body.sha);
    } else throw new Error("CI runner workflow verification failed");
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
  return { createPrivateRepo, getRepo, provisionRunner, dispatchWorkflow, fetchRunLogs, publicKey, getPublicKey: publicKey, listSecrets, listSecretNames: listSecrets, putSecret, setSecret: putSecret, deleteSecret, removeSecret: deleteSecret };
}
