import assert from "node:assert/strict";
import { createPublicKey, generateKeyPairSync, verify } from "node:crypto";
import test from "node:test";
import type { CiRun } from "./ci-dispatch.ts";
import {
  CiJobOidcNotConfiguredError, claimIdToken, jobOidcDiscovery, jobOidcIssuer, jobOidcKey, jobOidcSubject, loadJobOidcKey, mintJobIdToken,
} from "./ci-job-oidc.ts";

const pem = (key: ReturnType<typeof generateKeyPairSync>["privateKey"]) => key.export({ format: "pem", type: "pkcs8" }).toString();
const ec = pem(generateKeyPairSync("ec", { namedCurve: "P-256" }).privateKey);
const rsa = pem(generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey);
const run = {
  workspace_id: "11111111-1111-4111-8111-111111111111", repo_id: "22222222-2222-4222-8222-222222222222",
  workflow_dir: "app", job_name: "deploy", agent_identity: "agent-prod", secrets_from: "app/prod",
  ref: "main", head_sha: "a".repeat(40), trigger_event: "push:main", timeout_minutes: 20,
};
const decode = (part: string) => JSON.parse(Buffer.from(part, "base64url").toString());

for (const [alg, source] of [["ES256", ec], ["RS256", rsa]] as const) {
  test(`${alg} job identity verifies with the published key and carries every claim`, () => {
    const key = loadJobOidcKey(source);
    const issuer = jobOidcIssuer("https://app.example.test/");
    const now = new Date(1_750_000_000_000);
    const [head, body, signature] = mintJobIdToken(run, { issuer, key, now }).split(".");
    assert.deepEqual(decode(head), { alg, typ: "JWT", kid: key.kid });
    // Only what the JWKS publishes: a verifier has nothing else.
    const published = createPublicKey({ key: key.jwk, format: "jwk" });
    const verifier = alg === "ES256" ? { key: published, dsaEncoding: "ieee-p1363" as const } : published;
    assert.ok(verify("sha256", Buffer.from(`${head}.${body}`), verifier, Buffer.from(signature, "base64url")));
    const { jti, ...claims } = decode(body);
    assert.match(jti, /^[0-9a-f]{32}$/);
    assert.deepEqual(claims, {
      iss: "https://app.example.test/api/oidc/ci",
      sub: `workspace:${run.workspace_id}:repo:${run.repo_id}:event:push%3Amain:ref:main:folder:app:job:deploy`,
      aud: `urn:gitfacet:workspace:${run.workspace_id}`,
      workspace_id: run.workspace_id, repo_id: run.repo_id, workflow_dir: "app", job_name: "deploy",
      agent_identity: "agent-prod", secrets_from: "app/prod", ref: "main", head_sha: run.head_sha,
      trigger_event: "push:main", iat: 1_750_000_000, exp: 1_750_000_000 + 25 * 60,
    });
    for (const secret of ["d", "p", "q", "dp", "dq", "qi"]) assert.ok(!(secret in key.jwk));
    const discovery = jobOidcDiscovery(issuer, key);
    assert.equal(discovery.jwks_uri, `${issuer}/.well-known/jwks.json`);
    assert.deepEqual(discovery.id_token_signing_alg_values_supported, [alg]);
  });
}

test("a branch or folder name cannot imitate another field of the subject", () => {
  const subject = jobOidcSubject({ ...run, ref: "x:folder:prod:job:deploy*", workflow_dir: "a:b/c" });
  assert.equal(subject, `workspace:${run.workspace_id}:repo:${run.repo_id}:event:push%3Amain:ref:x%3Afolder%3Aprod%3Ajob%3Adeploy%2A:folder:a%3Ab/c:job:deploy`);
});

test("production requires a usable configured key; elsewhere one key serves the whole process", () => {
  assert.throws(() => jobOidcKey({ NODE_ENV: "production" }), CiJobOidcNotConfiguredError);
  assert.throws(() => jobOidcKey({ NODE_ENV: "production", CI_JOB_OIDC_PRIVATE_KEY: "nope" }), CiJobOidcNotConfiguredError);
  assert.equal(jobOidcKey({ NODE_ENV: "production", CI_JOB_OIDC_PRIVATE_KEY: ec }).kid, loadJobOidcKey(ec).kid);
  assert.equal(loadJobOidcKey(ec.replaceAll("\n", "\\n")).kid, loadJobOidcKey(ec).kid);
  assert.equal(jobOidcKey({}).kid, jobOidcKey({}).kid);
  for (const weak of [generateKeyPairSync("rsa", { modulusLength: 1024 }), generateKeyPairSync("ec", { namedCurve: "P-384" })]) {
    assert.throws(() => loadJobOidcKey(pem(weak.privateKey)), CiJobOidcNotConfiguredError);
  }
});

test("in production without a key, a managed claim has no identity and a pool claim fails", () => {
  const options = { issuer: jobOidcIssuer("https://app.example.test"), now: new Date(1_750_000_000_000) };
  const mint = (runner_provider: CiRun["runner_provider"], CI_JOB_OIDC_PRIVATE_KEY?: string) =>
    claimIdToken({ ...run, runner_provider } as CiRun, options, { NODE_ENV: "production", CI_JOB_OIDC_PRIVATE_KEY });
  for (const provider of ["fly", "mock"] as const) {
    for (const unset of [undefined, "", " "]) assert.equal(mint(provider, unset), undefined);
    assert.equal(mint(provider, ec)?.split(".").length, 3);
    assert.throws(() => mint(provider, "nope"), CiJobOidcNotConfiguredError);
  }
  assert.throws(() => mint("pool"), CiJobOidcNotConfiguredError);
  assert.equal(mint("pool", ec)?.split(".").length, 3);
});
