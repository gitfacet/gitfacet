import test from "node:test";
import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, readFileSync } from "node:fs";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, ciBootstrapperWorkflow } from "./ci-runners.ts";
import { parseCiRunnerConfig } from "./github-ci-config.ts";
import { parse } from "yaml";
import { generateKeyPairSync } from "node:crypto";
import { createCiRunnerClient, createCiRunnerTokenProvider, isCiRunnerRepoName, RunnerRepoNotFoundError, StaleCiPublicKeyError } from "./ci-runners.ts";
import { InstallationMutationQueue, StorageValidationError } from "./github-storage.ts";

test("runner derivation matches the ACL byte encoding", () => {
  assert.equal(deriveSecretRunnerRepo("w", "r", "app/prod"), "ci-7e2b51637fdb0e6ce30f91d3");
  assert.equal(deriveNoSecretRunnerRepo("w", "r"), "ci-0eb36e8e5fdb5b6b9acf1617");
  assert.equal(deriveSecretRunnerRepo("w", "r", "__nosecrets__"), deriveSecretRunnerRepo("w", "r", "__nosecrets__"));
  assert.notEqual(deriveSecretRunnerRepo("w", "r", "__nosecrets__"), deriveNoSecretRunnerRepo("w", "r"));
});

test("CI configuration is independent and refuses production mock mode", () => {
  assert.equal(parseCiRunnerConfig({ GITHUB_CI_MODE: "disabled" }).org, undefined);
  assert.throws(() => parseCiRunnerConfig({ NODE_ENV: "production", GITHUB_CI_MODE: "mock" }), /production/);
});

test("bootstrapper is valid strict workflow YAML and emits structured outputs", () => {
  const workflow = ciBootstrapperWorkflow({ ciUrl: "https://ci.example.test", gatewayUrl: "https://git.example.test" });
  const parsed = parse(workflow) as Record<string, unknown>;
  assert.deepEqual(parsed.permissions, { "id-token": "write" });
  assert.deepEqual(parsed.env, { GITFACET_CI_URL: "${{ vars.GITFACET_CI_URL }}", GITFACET_GATEWAY_URL: "${{ vars.GITFACET_GATEWAY_URL }}" });
  assert.match(workflow, /jq -er '\.token'/);
  assert.match(workflow, />> "\$\{GITHUB_OUTPUT\}"/);
  const noSecret = ciBootstrapperWorkflow({ noSecret: true });
  assert.doesNotThrow(() => parse(noSecret));
  assert.match(noSecret, /ACTIONS_CACHE_URL: ''/);
  assert.doesNotMatch(noSecret, /ALL_SECRETS|GFCT_SECRET_|GITHUB_ENV/);
  const [, execStep = ""] = workflow.split("- name: Execute pinned commands");
  assert.doesNotMatch(execStep, /ALL_SECRETS|toJSON\(secrets\)/);
  assert.match(workflow, /set -euo pipefail/);
  assert.doesNotMatch(readFileSync(new URL("./ci-runners.ts", import.meta.url), "utf8"), /node:child_process/);
  for (const source of [workflow, noSecret]) {
    const scripts: string[] = [];
    const lines = source.split("\n");
    for (let i = 0; i < lines.length; i++) {
      if (!/^\s+run:\s*\|\s*$/.test(lines[i])) continue;
      const body: string[] = [];
      for (i += 1; i < lines.length && /^\s{10}/.test(lines[i]); i++) body.push(lines[i].slice(10));
      i -= 1;
      scripts.push(body.join("\n"));
    }
    assert.ok(scripts.length >= 3, `expected at least 3 run script blocks, got ${scripts.length}`);
    assert.ok(scripts.some((script) => script.includes("set -euo pipefail")));
    for (const script of scripts) assert.equal(spawnSync("bash", ["-n"], { input: script }).status, 0);
  }
});

test("CI token provider scopes ci runner names and permissions", async () => {
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const bodies: Record<string, unknown>[] = [];
  const provider = createCiRunnerTokenProvider({
    appId: "ci-app",
    privateKey: () => privateKey,
    fetch: async (_url, init) => {
      bodies.push(JSON.parse(String(init?.body)));
      return Response.json({ token: "ghs_ci", expires_at: new Date(Date.now() + 3_600_000).toISOString() });
    },
  });
  const target = { installationId: 7, storageRepoName: "ci-0123456789abcdef01234567" };
  assert.equal(isCiRunnerRepoName(target.storageRepoName), true);
  assert.equal(isCiRunnerRepoName("r-0123456789abcdef0123456789"), false);
  await provider.repoWriteToken(target);
  assert.deepEqual(bodies[0], { repositories: [target.storageRepoName], permissions: { contents: "write", workflows: "write", secrets: "write", actions: "write", actions_variables: "write", metadata: "read" } });
  await provider.repoAdminToken?.(target);
  assert.deepEqual(bodies[1], { repositories: [target.storageRepoName], permissions: { administration: "write", metadata: "read" } });
  await provider.repoReadToken(target);
  assert.deepEqual(bodies[2], { repositories: [target.storageRepoName], permissions: { contents: "read", secrets: "read", actions: "read", actions_variables: "read", metadata: "read" } });
  await assert.rejects(() => provider.repoReadToken({ ...target, storageRepoName: "bad" }));
});

test("CI token 422 distinguishes missing runner repository from permission errors", async () => {
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const target = { installationId: 7, storageRepoName: "ci-0123456789abcdef01234567" };

  const missingProvider = createCiRunnerTokenProvider({
    appId: "ci-app",
    privateKey: () => privateKey,
    fetch: async () =>
      new Response(JSON.stringify({ message: "There is at least one repository that does not exist" }), {
        status: 422,
        headers: { "content-type": "application/json" },
      }),
  });
  await assert.rejects(() => missingProvider.repoReadToken(target), RunnerRepoNotFoundError);

  const permProvider = createCiRunnerTokenProvider({
    appId: "ci-app",
    privateKey: () => privateKey,
    fetch: async () =>
      new Response(JSON.stringify({ message: "The permissions requested are not granted to this installation." }), {
        status: 422,
        headers: { "content-type": "application/json" },
      }),
  });
  await assert.rejects(() => permProvider.repoReadToken(target), StorageValidationError);
});

test("real CI runner client maps 422 after key rotation to StaleCiPublicKeyError", async () => {
  const token = { token: "ghs_test", expires_at: new Date(Date.now() + 3_600_000).toISOString(), expiresAt: new Date(Date.now() + 3_600_000).toISOString() };
  const tokens = {
    repoWriteToken: async () => token,
    repoReadToken: async () => token,
    repoAdminToken: async () => token,
    adminProvisionToken: async () => token,
  };
  const target = { org: "customer-ci", installationId: 7, repoName: "ci-0123456789abcdef01234567" };
  let activeKeyId = "key-2";
  const client = createCiRunnerClient({
    tokens,
    queue: new InstallationMutationQueue({ minIntervalMs: 0 }),
    maxRetries: 0,
    fetch: async (url, init) => {
      const targetUrl = String(url);
      if (init?.method === "PUT" && targetUrl.endsWith("/actions/secrets/API_KEY")) {
        return new Response(JSON.stringify({ message: "Invalid key_id" }), { status: 422, headers: { "content-type": "application/json" } });
      }
      if (targetUrl.endsWith("/actions/secrets/public-key")) {
        return Response.json({ key_id: activeKeyId, key: Buffer.from(new Uint8Array(32)).toString("base64") });
      }
      return new Response("unexpected", { status: 500 });
    },
  });

  await assert.rejects(() => client.putSecret(target, "API_KEY", "cipher", "key-1"), StaleCiPublicKeyError);

  activeKeyId = "key-1";
  await assert.rejects(() => client.putSecret(target, "API_KEY", "cipher", "key-1"), StorageValidationError);
});

test("runner dispatch uses only main ref and job_id input, and logs enforce byte caps", async () => {
  const requests: Request[] = [];
  const tokens = { async repoWriteToken() { return { token: "token", expires_at: new Date(Date.now() + 60_000).toISOString() }; }, async repoReadToken() { return { token: "token", expires_at: new Date(Date.now() + 60_000).toISOString() }; } } as any;
  const client = createCiRunnerClient({ tokens, fetch: async (url, init) => { requests.push(new Request(url, init)); if (String(url).includes("logs")) return new Response(new Uint8Array([1, 2, 3])); return new Response(null, { status: 204 }); } });
  const target = { org: "acme", repoName: "ci-0123456789abcdef01234567", installationId: 1 };
  await client.dispatchWorkflow(target, "01AR3NDEKTSV4RRFFQ69G5FAVX");
  assert.deepEqual(await requests[0].json(), { ref: "main", inputs: { job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX" } });
  await assert.rejects(() => client.fetchRunLogs(target, 1, 2), /too large/);
});

function executeJob(commands: string, env: Record<string, string> = {}) {
  const script = parse(ciBootstrapperWorkflow({ declaredSecrets: ["SSH_KEY"] })).jobs.run.steps[1].run
    .replace("${{ steps.claim.outputs.commands_b64 }}", Buffer.from(commands).toString("base64"))
    .replace("${{ steps.claim.outputs.timeout_minutes }}", "1");
  const cwd = mkdtempSync(join(tmpdir(), "gfct-job-"));
  try {
    return spawnSync("bash", ["-c", 'git() { if [[ $1 == init ]]; then mkdir source; fi; }\n' + script], {
      cwd, encoding: "utf8", env: { PATH: process.env.PATH, GITFACET_TOKEN: "test", CLONE_URL: "fixture",
        GITFACET_ALLOWLIST: '["SSH_KEY"]', ...env },
    });
  } finally { rmSync(cwd, { recursive: true, force: true }); }
}

test("generated Bash stops before deployment on command and pipeline failures", () => {
  for (const commands of ["false\necho DEPLOY", "false | true\necho DEPLOY", 'echo "$UNSET"\necho DEPLOY']) {
    const job = executeJob(commands);
    assert.equal(job.status, 1, job.stderr);
    assert.doesNotMatch(job.stdout, /DEPLOY/);
  }
});

test("only sorted declared secrets are bound and the fresh claim narrows them line by line", () => {
  const workflow = ciBootstrapperWorkflow({ declaredSecrets: ["SSH_KEY", "OLD", "SSH_KEY"] });
  assert.doesNotMatch(workflow, /toJSON\(secrets\)/);
  assert.match(workflow, /^# gitfacet-ci-bootstrapper: v2\n/);
  const [claim, execute, report] = parse(workflow).jobs.run.steps;
  assert.deepEqual(Object.keys(claim.env), ["JOB_ID", "GFCT_SECRET_OLD", "GFCT_SECRET_SSH_KEY"]);
  assert.equal(claim.env.GFCT_SECRET_SSH_KEY, "${{ secrets.SSH_KEY }}");
  assert.doesNotMatch(JSON.stringify([execute, report]), /GFCT_SECRET_|secrets\./);
  assert.doesNotMatch(ciBootstrapperWorkflow({ declaredSecrets: [] }), /GFCT_SECRET_/);
  assert.doesNotMatch(ciBootstrapperWorkflow({ noSecret: true, declaredSecrets: ["SSH_KEY"] }), /GFCT_SECRET_/);
  for (const name of ["bad", "A\nB", "A-B", "A".repeat(65), "GITFACET_TOKEN", "GITHUB_TOKEN"]) {
    assert.throws(() => ciBootstrapperWorkflow({ declaredSecrets: [name] }), /invalid/);
  }
  const key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAAB\n\nAAAAMwAAAAtzc2gtZWQyNTUxOQAAACB0ZXN0Cg==\n-----END OPENSSH PRIVATE KEY-----\n";
  const cwd = mkdtempSync(join(tmpdir(), "gfct-claim-"));
  try {
    const result = spawnSync("bash", ["-c", `curl() { if [[ $* == *claim ]]; then echo "$RESPONSE"; else echo '{"value":"oidc"}'; fi; }
${claim.run}
[[ -z "\${!GFCT_SECRET_*}" ]]`], {
      cwd, encoding: "utf8", env: {
        PATH: process.env.PATH, GFCT_SECRET_SSH_KEY: key, GFCT_SECRET_OLD: "revoked",
        GITHUB_ENV: "env", GITHUB_OUTPUT: "out", ACTIONS_ID_TOKEN_REQUEST_TOKEN: "fixture",
        ACTIONS_ID_TOKEN_REQUEST_URL: "url", JOB_ID: "job", GITFACET_CI_URL: "url",
        RESPONSE: JSON.stringify({ token: "git", callback_token: "callback", head_sha: "head", timeout_minutes: 1,
          commands_b64: "YQ==", allowlist_json: ["SSH_KEY", "ADDED_LATER"], clone_url: "url" }),
      },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(result.stdout.trim().split("\n").slice(2), key.split("\n").filter(Boolean).map(line => "::add-mask::" + line));
    assert.match(readFileSync(join(cwd, "out"), "utf8"), /^allowlist_json=\["SSH_KEY"\]$/m);
    const contents = readFileSync(join(cwd, "env"), "utf8");
    const delimiter = contents.split("\n")[0].split("<<")[1];
    assert.match(delimiter, /^GITFACET_EOF_[a-f0-9]{32}$/);
    assert.equal(contents, `SSH_KEY<<${delimiter}\n${key}\n${delimiter}\n`);
    const job = executeJob('[[ ! -v OLD && ! -v GITFACET_TOKEN && ! -v ACTIONS_ID_TOKEN_REQUEST_TOKEN ]]\nprintf "%s" "$SSH_KEY"', {
      SSH_KEY: key, OLD: "unlisted\nsecret", ACTIONS_ID_TOKEN_REQUEST_TOKEN: "fixture",
    });
    assert.equal(job.status, 0, job.stderr);
    assert.equal(job.stdout.slice(job.stdout.indexOf("\n") + 1), key);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

test("workflow create, v1 upgrade, declaration changes, foreign trees and indexing lag", async () => {
  const target = { org: "acme", installationId: 7, repoName: deriveSecretRunnerRepo("a", "b", "c") };
  const token = async () => ({ token: "test", expires_at: "2030-01-01T00:00:00Z", expiresAt: "2030-01-01T00:00:00Z" });
  let content = "", extra = false, dispatches = 0;
  const writes: string[] = [];
  const client = createCiRunnerClient({
    tokens: { repoWriteToken: token, repoReadToken: token, adminProvisionToken: token },
    queue: new InstallationMutationQueue({ minIntervalMs: 0 }),
    fetch: async (url, init) => {
      const path = new URL(url.toString()).pathname;
      if (path.endsWith("/dispatches")) return new Response(null, { status: ++dispatches === 1 ? 404 : 204 });
      if (path.endsWith("/repos") && content) return Response.json({ message: "already exists" }, { status: 422 });
      if (path.endsWith("/repos") || path.endsWith(target.repoName)) return Response.json({
        id: 1, private: true, default_branch: "main", name: target.repoName, full_name: "acme/" + target.repoName,
      });
      if (path.endsWith("/git/trees/main")) return Response.json({ tree: [
        { path: ".github/workflows/gitfacet-run.yml", type: "blob", sha: "blob" },
        ...(extra ? [{ path: "foreign", type: "blob" }] : []),
      ] });
      assert.ok(path.endsWith("gitfacet-run.yml"));
      if (init?.method === "PUT") {
        const body = JSON.parse(String(init.body));
        assert.equal(body.sha, content ? "blob" : undefined);
        content = Buffer.from(body.content, "base64").toString();
        writes.push(content);
        return Response.json({});
      }
      return content ? Response.json({ content: Buffer.from(content).toString("base64"), encoding: "base64", sha: "blob" }) : new Response(null, { status: 404 });
    },
  });
  await client.provisionRunner(target);
  await client.dispatchWorkflow(target, "01AR3NDEKTSV4RRFFQ69G5FAVX");
  assert.equal(dispatches, 2);
  content = "# v1";
  await client.provisionRunner(target);
  assert.equal(content, ciBootstrapperWorkflow());
  await client.provisionRunner(target, false, ["B", "A"]);
  await client.provisionRunner(target, false, ["A", "B"]);
  assert.equal(writes.length, 3);
  assert.equal(content, ciBootstrapperWorkflow({ declaredSecrets: ["A", "B"] }));
  extra = true;
  await assert.rejects(client.provisionRunner(target), /tree verification/);
  assert.equal(writes.length, 3);
});

test("blank OIDC audience settings fall back to the trimmed legacy audience or default", () => {
  for (const blank of ["", "  "]) {
    const env = { GITHUB_CI_OIDC_AUDIENCE: blank, GITFACET_CI_OIDC_AUDIENCE: " legacy " };
    assert.equal(parseCiRunnerConfig(env).audience, "legacy");
    assert.equal(parseCiRunnerConfig({ ...env, GITFACET_CI_OIDC_AUDIENCE: blank }).audience, "gitfacet-ci");
  }
  assert.equal(parseCiRunnerConfig({ GITHUB_CI_OIDC_AUDIENCE: " current " }).audience, "current");
});
