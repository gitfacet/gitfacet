// Federated job identity (ADR-030): a short-lived JWT that a CI job exchanges for cloud
// credentials. Verifiers find the key through /api/oidc/ci/.well-known/openid-configuration.
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomBytes, sign, type KeyObject } from "node:crypto";
import type { CiRun } from "./ci-dispatch.ts";

export class CiJobOidcNotConfiguredError extends Error {
  constructor(message = "CI_JOB_OIDC_PRIVATE_KEY is not configured") { super(message); this.name = "CiJobOidcNotConfiguredError"; }
}
export type JobOidcKey = { privateKey: KeyObject; alg: "ES256" | "RS256"; kid: string; jwk: Record<string, string> };

/** The job's timeout, plus the grace the callback has. */
const GRACE_SECONDS = 5 * 60;

export function loadJobOidcKey(pem: string): JobOidcKey {
  let privateKey: KeyObject;
  try { privateKey = createPrivateKey(pem.replaceAll("\\n", "\n")); }
  catch { throw new CiJobOidcNotConfiguredError("CI_JOB_OIDC_PRIVATE_KEY is not a PEM private key"); }
  const details = privateKey.asymmetricKeyDetails;
  const ec = privateKey.asymmetricKeyType === "ec" && details?.namedCurve === "prime256v1";
  const rsa = privateKey.asymmetricKeyType === "rsa" && (details?.modulusLength ?? 0) >= 2048;
  if (!ec && !rsa) throw new CiJobOidcNotConfiguredError("CI_JOB_OIDC_PRIVATE_KEY must be a P-256 or an RSA key of at least 2048 bits");
  const { kty, crv, x, y, n, e } = createPublicKey(privateKey).export({ format: "jwk" }) as Record<string, string>;
  // RFC 7638 thumbprint: required members only, in lexicographic order.
  const members: Record<string, string> = ec ? { crv, kty, x, y } : { e, kty, n };
  const kid = createHash("sha256").update(JSON.stringify(members)).digest("base64url");
  const alg = ec ? "ES256" : "RS256";
  return { privateKey, alg, kid, jwk: { ...members, kid, alg, use: "sig" } };
}

const cache = globalThis as { gitfacetJobOidc?: { pem: string; key: JobOidcKey } };

/** The configured signing key. Outside production, a key generated for the process replaces it. */
export function jobOidcKey(env: Record<string, string | undefined> = process.env): JobOidcKey {
  const configured = env.CI_JOB_OIDC_PRIVATE_KEY?.trim() ?? "";
  if (!configured && env.NODE_ENV === "production") throw new CiJobOidcNotConfiguredError();
  if (cache.gitfacetJobOidc?.pem === configured) return cache.gitfacetJobOidc.key;
  const pem = configured || generateKeyPairSync("ec", { namedCurve: "P-256" }).privateKey.export({ format: "pem", type: "pkcs8" }).toString();
  const key = loadJobOidcKey(pem);
  cache.gitfacetJobOidc = { pem: configured, key };
  return key;
}

/**
 * The identity a claim delivers. Managed runners predate it: in production without a key, their jobs
 * start without one. Pools require it, and a key that is set but unusable is an error for both.
 */
export function claimIdToken(run: CiRun, options: { issuer: string; now: Date }, env: Record<string, string | undefined> = process.env): string | undefined {
  if (run.runner_provider !== "pool" && env.NODE_ENV === "production" && !env.CI_JOB_OIDC_PRIVATE_KEY?.trim()) return undefined;
  return mintJobIdToken(run, { ...options, key: jobOidcKey(env) });
}

export const jobOidcIssuer = (appUrl: string) => `${appUrl.replace(/\/+$/, "")}/api/oidc/ci`;
export const jobOidcAudience = (workspaceId: string) => `urn:gitfacet:workspace:${workspaceId}`;

export function jobOidcDiscovery(issuer: string, key: JobOidcKey) {
  return {
    issuer,
    jwks_uri: `${issuer}/.well-known/jwks.json`,
    response_types_supported: ["id_token"],
    subject_types_supported: ["public"],
    id_token_signing_alg_values_supported: [key.alg],
    claims_supported: ["iss", "sub", "aud", "iat", "exp", "jti", "workspace_id", "repo_id", "workflow_dir",
      "job_name", "agent_identity", "secrets_from", "ref", "head_sha", "trigger_event"],
  };
}

type OidcRun = Pick<CiRun, "workspace_id" | "repo_id" | "workflow_dir" | "job_name" | "agent_identity" |
  "secrets_from" | "ref" | "head_sha" | "trigger_event" | "timeout_minutes">;

/** Many clouds can only test `sub`, so it names everything a policy needs. Values are escaped:
 * a folder or branch name containing ":" or "*" cannot imitate another field. */
export function jobOidcSubject(run: OidcRun): string {
  const part = (value: string) => encodeURIComponent(value).replaceAll("%2F", "/").replaceAll("*", "%2A");
  return `workspace:${run.workspace_id}:repo:${run.repo_id}:event:${part(run.trigger_event)}:ref:${part(run.ref)}:folder:${part(run.workflow_dir)}:job:${part(run.job_name)}`;
}

export function mintJobIdToken(run: OidcRun, input: { issuer: string; key: JobOidcKey; now: Date }): string {
  const iat = Math.floor(input.now.getTime() / 1000);
  const claims = {
    iss: input.issuer,
    sub: jobOidcSubject(run),
    aud: jobOidcAudience(run.workspace_id),
    workspace_id: run.workspace_id,
    repo_id: run.repo_id,
    workflow_dir: run.workflow_dir,
    job_name: run.job_name,
    agent_identity: run.agent_identity,
    secrets_from: run.secrets_from ?? null,
    ref: run.ref,
    head_sha: run.head_sha,
    trigger_event: run.trigger_event,
    jti: randomBytes(16).toString("hex"),
    iat,
    exp: iat + run.timeout_minutes * 60 + GRACE_SECONDS,
  };
  const encode = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const signed = `${encode({ alg: input.key.alg, typ: "JWT", kid: input.key.kid })}.${encode(claims)}`;
  const signature = sign("sha256", Buffer.from(signed), input.key.alg === "ES256"
    ? { key: input.key.privateKey, dsaEncoding: "ieee-p1363" } : input.key.privateKey);
  return `${signed}.${signature.toString("base64url")}`;
}
