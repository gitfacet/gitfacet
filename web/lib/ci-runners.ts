import { sha256 } from "@noble/hashes/sha2.js";
import { blake2b } from "@noble/hashes/blake2.js";
import nacl from "tweetnacl";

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

/** Libsodium-compatible crypto_box_seal. The caller supplies GitHub's base64 public key. */
export function sealSecret(publicKeyBase64: string, plaintext: string | Uint8Array): string {
  const raw = decodeBase64(publicKeyBase64);
  if (raw.length !== nacl.box.publicKeyLength) throw new Error("invalid GitHub public key");
  const recipient = new Uint8Array(raw);
  const ephemeral = nacl.box.keyPair();
  const nonce = blake2b(concat(ephemeral.publicKey, recipient), { dkLen: 24 });
  const shared = nacl.box.before(recipient, ephemeral.secretKey);
  const message = typeof plaintext === "string" ? new TextEncoder().encode(plaintext) : plaintext;
  const ciphertext = nacl.secretbox(message, nonce, shared);
  return encodeBase64(concat(ephemeral.publicKey, ciphertext));
}

function concat(a: Uint8Array, b: Uint8Array): Uint8Array {
  const out = new Uint8Array(a.length + b.length);
  out.set(a);
  out.set(b, a.length);
  return out;
}

function decodeBase64(value: string): Uint8Array {
  if (typeof atob === "function") {
    const text = atob(value);
    return Uint8Array.from(text, (c) => c.charCodeAt(0));
  }
  return new Uint8Array(Buffer.from(value, "base64"));
}

function encodeBase64(value: Uint8Array): string {
  if (typeof btoa === "function") {
    let text = "";
    for (const byte of value) text += String.fromCharCode(byte);
    return btoa(text);
  }
  return Buffer.from(value).toString("base64");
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
  "  GITFACET_CI_URL: __GITFACET_CI_URL__",
  "  GITFACET_GATEWAY_URL: __GITFACET_GATEWAY_URL__",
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
  let workflow = WORKFLOW_LINES.join("\n")
    .replaceAll("__GITFACET_CI_URL__", input.ciUrl || "https://git.gitfacet.com")
    .replaceAll("__GITFACET_GATEWAY_URL__", input.gatewayUrl || "https://git.gitfacet.com");
  if (input.noSecret) {
    workflow = workflow.replace("name: GitFacet CI", "name: GitFacet CI\n# actions/cache is intentionally disabled for no-secret jobs");
    workflow = workflow.replace("    runs-on: ubuntu-latest", "    runs-on: ubuntu-latest\n    env:\n      ACTIONS_CACHE_URL: ''\n      ACTIONS_RUNTIME_URL: ''");
  }
  return workflow;
}

export const CI_BOOTSTRAPPER = ciBootstrapperWorkflow();
export const CI_NO_SECRET_BOOTSTRAPPER = ciBootstrapperWorkflow({ noSecret: true });
