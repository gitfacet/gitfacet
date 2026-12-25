// GitFacet Runner Protocol v1 (ADR-030): validation, canonical signature and label matching.
// Pure: the database side is in lib/server/ci-runner-pools.ts.
import { createHash, createPublicKey, randomBytes, verify } from "node:crypto";
import { z } from "zod";
import { MAX_RUNNER_LABELS, RUNNER_LABEL } from "./ci-workflow.ts";

export const POLL_INTERVAL_MS = 3000;
export const LEASE_SECONDS = 60;
/** How long a job may wait for a free runner of its pool. */
export const POOL_QUEUE_MINUTES = 60;
export const REGISTRATION_TOKEN_MINUTES = 60;
export const SIGNATURE_WINDOW_SECONDS = 60;
export const MAX_RUNNER_BODY_BYTES = 16 * 1024;
export const MAX_POOL_LABELS = 32;
/** A libsodium sealed box adds 48 bytes to the value. */
export const SEALED_BOX_OVERHEAD = 48;
export const MAX_SECRET_CIPHERTEXT_BYTES = 64 * 1024 + SEALED_BOX_OVERHEAD;

export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const JOB_ID = /^[0-9A-HJKMNP-TV-Z]{26}$/;

const sha256 = (value: string | Uint8Array) => createHash("sha256").update(value).digest("hex");

/** Decodes canonical, padded base64 of an exact length. */
export function decodeKey(value: string, bytes: number): Buffer | null {
  const raw = Buffer.from(value, "base64");
  return raw.length === bytes && raw.toString("base64") === value ? raw : null;
}
const key32 = z.string().max(64).refine((value) => decodeKey(value, 32) !== null, "expected a base64 32-byte key");
const label = z.string().regex(RUNNER_LABEL);
// managed: is reserved, so a pool can never capture the jobs of managed runners.
const poolLabels = z.array(label.refine((value) => !value.startsWith("managed:"))).min(1).max(MAX_POOL_LABELS)
  .refine((labels) => new Set(labels).size === labels.length);

export const createPoolSchema = z.strictObject({
  name: z.string().regex(/^[a-z0-9][a-z0-9._-]{0,63}$/),
  labels: poolLabels,
  encryption_public_key_b64: key32.optional(),
  /** Whether the first registration token only registers single-use runners. */
  ephemeral_only: z.boolean().default(false),
});
export const updatePoolSchema = z.strictObject({
  labels: poolLabels.optional(),
  encryption_public_key_b64: key32.optional(),
}).refine((value) => Object.values(value).some((entry) => entry !== undefined));
export const createTokenSchema = z.strictObject({ ephemeral_only: z.boolean().default(false) });

export const registerSchema = z.strictObject({
  registration_token: z.string().min(1).max(256),
  // Shown to admins: printable ASCII only.
  name: z.string().regex(/^[\x21-\x7e](?:[\x20-\x7e]{0,98}[\x21-\x7e])?$/),
  ephemeral: z.boolean(),
  signing_public_key_b64: key32,
  encryption_public_key_b64: key32.optional(),
  labels: z.array(label).max(MAX_POOL_LABELS).optional(),
});
export type RegisterInput = z.infer<typeof registerSchema>;
export const pollSchema = z.strictObject({
  // Unknown capabilities are ignored: a newer runner may report more.
  capabilities: z.object({
    docker: z.boolean().optional(),
    arch: z.string().max(64).optional(),
    os: z.string().max(64).optional(),
  }).optional(),
});
export const poolClaimSchema = z.strictObject({ job_id: z.string().regex(JOB_ID), lease_id: z.string().regex(UUID) });

/** Every requested label must be on the pool. An empty request matches nothing. */
export function matchesLabels(requested: readonly string[], offered: readonly string[]): boolean {
  return requested.length > 0 && requested.length <= MAX_RUNNER_LABELS && requested.every((value) => offered.includes(value));
}

export function newRegistrationToken(): { token: string; hash: string } {
  const token = `gfrt_${randomBytes(32).toString("base64url")}`;
  return { token, hash: sha256(token) };
}
export const registrationTokenHash = (token: string) => sha256(token);

/** Names a pool's encryption key: the first 16 hex characters of its SHA-256. */
export const encryptionKeyId = (publicKeyB64: string) => sha256(Buffer.from(publicKeyB64, "base64")).slice(0, 16);

/** A sealed box in canonical base64. Its content cannot be checked: only the pool can open it. */
export function validCiphertext(value: string): boolean {
  const raw = Buffer.from(value, "base64");
  return raw.length > SEALED_BOX_OVERHEAD && raw.length <= MAX_SECRET_CIPHERTEXT_BYTES && raw.toString("base64") === value;
}

export function canonicalRunnerRequest(method: string, path: string, timestamp: string, nonce: string, body: Uint8Array): string {
  return [method.toUpperCase(), path, timestamp, nonce, sha256(body)].join("\n");
}

const ED25519_SPKI = Buffer.from("302a300506032b6570032100", "hex");
export function verifyEd25519(publicKeyB64: string, message: string, signature: Uint8Array): boolean {
  const raw = decodeKey(publicKeyB64, 32);
  if (!raw || signature.length !== 64) return false;
  try {
    const key = createPublicKey({ key: Buffer.concat([ED25519_SPKI, raw]), format: "der", type: "spki" });
    return verify(null, Buffer.from(message, "utf8"), key, signature);
  } catch { return false; }
}

export type RunnerSignature = { runnerId: string; timestamp: string; nonce: string; signature: Buffer };

/** Reads the signature headers. Null when one is missing, malformed or outside the ±60 s window. */
export function readRunnerSignature(headers: Headers, nowSeconds: number): RunnerSignature | null {
  const runnerId = headers.get("x-gitfacet-runner-id") ?? "";
  const timestamp = headers.get("x-gitfacet-timestamp") ?? "";
  const nonce = headers.get("x-gitfacet-nonce") ?? "";
  const signature = /^ed25519=([A-Za-z0-9+/]{86}==)$/.exec(headers.get("x-gitfacet-signature") ?? "")?.[1];
  if (!UUID.test(runnerId) || !/^[0-9]{1,12}$/.test(timestamp) || !/^[0-9a-f]{32}$/.test(nonce) || !signature) return null;
  if (Math.abs(nowSeconds - Number(timestamp)) > SIGNATURE_WINDOW_SECONDS) return null;
  return { runnerId, timestamp, nonce, signature: Buffer.from(signature, "base64") };
}

export function verifyRunnerRequest(req: Request, body: Uint8Array, parsed: RunnerSignature, publicKeyB64: string): boolean {
  const canonical = canonicalRunnerRequest(req.method, new URL(req.url).pathname, parsed.timestamp, parsed.nonce, body);
  return verifyEd25519(publicKeyB64, canonical, parsed.signature);
}
