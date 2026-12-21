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

export const CI_BOOTSTRAPPER = `name: GitFacet CI\n\non:\n  workflow_dispatch:\n    inputs:\n      job_id:\n        required: true\n        type: string\n\npermissions:\n  id-token: write\n\nconcurrency:\n  group: gitfacet-ci-job\n  cancel-in-progress: false\n\njobs:\n  run:\n    runs-on: ubuntu-latest\n    steps:\n      - name: Claim job\n        id: claim\n        shell: bash\n        env:\n          JOB_ID: \${{ inputs.job_id }}\n          OIDC_AUDIENCE: gitfacet-ci\n        run: |\n          set -euo pipefail\n          token=\$(curl --fail-with-body --silent --show-error -H "Authorization: bearer \${ACTIONS_ID_TOKEN_REQUEST_TOKEN}" "\${ACTIONS_ID_TOKEN_REQUEST_URL}&audience=\${OIDC_AUDIENCE}")\n          response=\$(curl --fail-with-body --silent --show-error -X POST -H "Content-Type: application/json" -d "{\\\"job_id\\\":\\\"\${JOB_ID}\\\",\\\"oidc_token\\\":\${token}}" "\${GITFACET_CI_URL}/api/internal/ci/claim")\n          printf '%s' "\${response}" > "\${GITHUB_OUTPUT}"\n      - name: Execute pinned commands\n        shell: bash\n        env:\n          GITFACET_TOKEN: \${{ steps.claim.outputs.token }}\n        run: |\n          set -euo pipefail\n          unset GITHUB_TOKEN GH_TOKEN ACTIONS_RUNTIME_TOKEN ACTIONS_ID_TOKEN_REQUEST_TOKEN ACTIONS_ID_TOKEN_REQUEST_URL\n          git clone --no-checkout "\${GITFACET_GATEWAY_URL}" source\n          cd source\n          git checkout --detach "\${{ steps.claim.outputs.head_sha }}"\n          # Commands and the allowlisted environment are supplied by the claim response.\n          timeout "\${{ steps.claim.outputs.timeout_minutes }}m" bash -c "\${{ steps.claim.outputs.commands }}"\n      - name: Report completion\n        if: always()\n        shell: bash\n        run: curl --fail-with-body --silent --show-error -X POST -H "Authorization: Bearer \${{ steps.claim.outputs.callback_token }}" -H 'Content-Type: application/json' -d '{"conclusion":"\${{ job.status }}"}' "\${GITFACET_CI_URL}/api/internal/ci/callback"\n`;

export const CI_NO_SECRET_BOOTSTRAPPER = CI_BOOTSTRAPPER.replace("name: GitFacet CI", "name: GitFacet CI\n# actions/cache is intentionally unavailable for no-secret jobs").replace("    runs-on: ubuntu-latest", "    runs-on: ubuntu-latest\n    env:\n      ACTIONS_CACHE_URL: ''\n      ACTIONS_RUNTIME_URL: ''");
