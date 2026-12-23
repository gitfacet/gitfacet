import { claimInternalNonce, readLimited } from "../internal-api.ts";
import { MAX_RUNNER_BODY_BYTES, readRunnerSignature, verifyRunnerRequest } from "../ci-runner-pools.ts";
import { loadActiveRunner, type Runner } from "./ci-runner-pools.ts";
import type { Queryable } from "./db.ts";

/** Reads a JSON body of a runner request. Undefined when it is too large or not JSON. */
export async function readRunnerBody(req: Request): Promise<{ raw: Uint8Array; json: unknown } | undefined> {
  const raw = await readLimited(req, MAX_RUNNER_BODY_BYTES);
  if (!raw) return undefined;
  try { return { raw, json: JSON.parse(new TextDecoder().decode(raw)) }; } catch { return undefined; }
}

/** Proves the caller holds the key of an active runner, once per nonce. Null for every failure. */
export async function authenticateRunner(req: Request, raw: Uint8Array, db: Queryable, nonceSecret: string): Promise<Runner | null> {
  const signature = readRunnerSignature(req.headers, Math.floor(Date.now() / 1000));
  if (!signature) return null;
  const runner = await loadActiveRunner(db, signature.runnerId);
  if (!runner || !verifyRunnerRequest(req, raw, signature, runner.signing_public_key_b64)) return null;
  // After the signature: an unauthenticated caller can neither burn nonces nor fill the table.
  return await claimInternalNonce(db, nonceSecret, req) ? runner : null;
}
