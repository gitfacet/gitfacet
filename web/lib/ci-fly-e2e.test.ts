import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, generateKeyPairSync, randomInt, randomUUID, sign } from "node:crypto";
import { once } from "node:events";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { PGlite } from "@electric-sql/pglite";
import { resolve } from "./acl.ts";
import { buildModel } from "./model.ts";
import { pullStore, type Evidence, type PullDb } from "./pull-store.ts";
import { pullService } from "./pulls.ts";
import { authorizeDispatch, dispatchDigest, type CiRun } from "./ci-dispatch.ts";
import { parseCiWorkflow } from "./ci-workflow.ts";
import { resolveRunnerTarget } from "./ci-provider.ts";
import { parseFlyCiConfig } from "./fly-ci-config.ts";
import { createFlyCiClient } from "./fly-ci-runners.ts";
import { claimCiJob } from "./ci-claim-service.ts";
import { claimIdToken } from "./ci-job-oidc.ts";
import { callbackCiJob } from "./ci-callback-service.ts";
import { CiRunNotFound, getCiRunLogs } from "./ci-runs-service.ts";
import { bindFlyMachine, completeCiRun, consumeCiRun, insertCiRun, purgeCiLogs, readCiLogs } from "./server/ci-lifecycle.ts";

const script = fileURLToPath(new URL("../../ci-runner/entrypoint.sh", import.meta.url));
const runnerImage = process.env.GITFACET_TEST_RUNNER_IMAGE;
// Named explicitly, or `docker run` warns on stderr when it differs from the machine's platform.
const imagePlatform = runnerImage && execFileSync("docker",
  ["image", "inspect", "--format", "{{.Os}}/{{.Architecture}}", runnerImage], { encoding: "utf8" }).trim();
const sha = (s: string) => createHash("sha256").update(s).digest("hex");

async function read(req: IncomingMessage) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  return Buffer.concat(chunks);
}

// Only a guard against a hang: starting PGlite takes most of the run and can exceed a minute on a
// busy runner. Each of the two runner processes keeps its own shorter limit below, which must expire first.
test("Fly Machines runs the OCI entrypoint against native OIDC, Git HTTP, CI and filtered PR checks", { timeout: runnerImage ? 300000 : 180000 }, async t => {
  const root = mkdtempSync(join(tmpdir(), "gfct-"));
  t.after(() => rmSync(root, { force: true, recursive: true }));
  const failures: unknown[] = [];
  async function listen(handler: (req: IncomingMessage, res: ServerResponse) => Promise<void>, socket?: string) {
    const server = createServer((req, res) => handler(req, res).catch(error => {
      failures.push(error);
      res.writeHead(500).end();
    }));
    if (socket) server.listen(socket);
    else server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => { server.closeAllConnections(); server.close(); });
    return socket ?? "http://127.0.0.1:" + (server.address() as AddressInfo).port;
  }

  const workspace = randomUUID(), repo = randomUUID();
  const pg = new PGlite();
  t.after(() => pg.close());
  await pg.exec("CREATE TABLE workspaces(id uuid PRIMARY KEY); CREATE TABLE workspace_repos(id uuid PRIMARY KEY, workspace_id uuid, UNIQUE(id,workspace_id))");
  for (const migration of ["0011_pull_requests", "0012_ci_runner_settings", "0013_ci_runs", "0015_ci_fly_machines", "0016_pull_merge_protections", "0018_ci_runner_pools", "0019_pr_parity_and_rulesets"]) {
    await pg.exec(readFileSync(new URL("../db/migrations/" + migration + ".sql", import.meta.url), "utf8"));
  }
  await pg.query("INSERT INTO workspace_repos VALUES($1,$2)", [repo, workspace]);
  const db = {
    async query(sql: string, values: unknown[] = []) {
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
    },
    async withTransaction(fn: (tx: PullDb) => Promise<unknown>) {
      await pg.exec("BEGIN");
      try { const result = await fn(db); await pg.exec("COMMIT"); return result; }
      catch (error) { await pg.exec("ROLLBACK"); throw error; }
    },
  } as PullDb;
  const store = pullStore(db, workspace, repo);
  const files: Record<string, string> = {
    ".permissions": "version: 2\ngrants:\n  alice: admin\n  bob: read\n  agent-ci: read\n",
    ".org/identities.yaml": "version: 3\nidentities:\n  alice: { type: user, sub: user_alice }\n  bob: { type: user, sub: user_bob }\n  agent-ci: { type: service, sub: mch_ci }\n",
    "prod/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-ci: read\nsecrets:\n  ci: [SSH_KEY]\n",
  };
  const model = await buildModel(Object.keys(files).map(path => ({ path, type: "file" as const })), async path => files[path]);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "main", "repo");
  writeFileSync(join(root, "repo", "source.txt"), "pinned");
  git("-C", "repo", "add", "source.txt");
  git("-C", "repo", "-c", "user.name=CI", "-c", "user.email=ci@example.test", "commit", "-qm", "source");
  const head = git("-C", "repo", "rev-parse", "HEAD");
  const token = randomUUID(), idToken = randomUUID();
  // Durations no other process has, to find these two in the machine's process list. They outlast the
  // time limit of a runner process, so a runner that waits for them fails.
  const lingering = [1, 2].map(n => `10${n}.${randomInt(1e8, 1e9)}`);
  // Looks for the duration alone: an emulated process shows as `/usr/bin/qemu-x86_64 /usr/bin/sleep 101.5`.
  const alive = (duration: string) => execFileSync("ps", ["-axww", "-o", "args"], { encoding: "utf8" }).includes(duration);
  const jobEnv = { GREETING: "it's $HOME\n\ttwo lines\n", EMPTY: "" };
  const basic = Buffer.from("gfct:" + token).toString("base64");
  let packs = 0;
  const gitUrl = await listen(async (req, res) => {
    assert.equal(req.headers.authorization, "Basic " + basic);
    const url = new URL(req.url!, "http://local");
    if (req.method === "POST") packs++;
    const raw = execFileSync("git", ["http-backend"], {
      cwd: root, input: await read(req), env: {
        PATH: process.env.PATH, GIT_PROJECT_ROOT: root, GIT_HTTP_EXPORT_ALL: "1",
        REQUEST_METHOD: req.method, PATH_INFO: url.pathname, QUERY_STRING: url.search.slice(1),
        CONTENT_TYPE: req.headers["content-type"], CONTENT_LENGTH: req.headers["content-length"],
      },
    });
    const split = raw.indexOf("\r\n\r\n");
    for (const line of raw.subarray(0, split).toString().split("\r\n")) {
      const [key, ...value] = line.split(": ");
      res.setHeader(key, value.join(": "));
    }
    res.end(raw.subarray(split + 4));
  });
  const actor = { iss: "issuer", sub: "alice", emails: [] };
  const evidence = { base: "a".repeat(40), target: "b".repeat(40), head, images: { ["b".repeat(40)]: ["source.txt"] } };
  const snapshot = { evidence, patch: [{ path: "source.txt", diff: "" }], writable: true };
  await store.create(actor, { source: "topic", target: "main", title: "Test", description: "" }, snapshot);
  const service = (sub: string) => pullService(store, { ...actor, sub }, "main", async items => items.map(item => {
    const { history, frozen } = item as { history: Evidence[]; frozen: boolean };
    const visible = history.every(e => Object.values(e.images).flat().every(path => resolve(model, sub, path, "file").role !== "none"));
    return !visible ? null : frozen ? { merged: false } : { ...snapshot, patch: [] };
  }));
  async function check(state: string, conclusion: string | null = null) {
    const { rows } = await pg.query("SELECT producer,state,conclusion FROM check_runs WHERE run_key=$1", [run.job_id]);
    assert.deepEqual(rows, [{ producer: "gitfacet-ci", state, conclusion }]);
    for (const sub of ["alice", "bob"]) {
      for (const action of ["view", "checks"]) {
        const response = await service(sub)(1, { action });
        const checks = action === "view" ? response.checks : response;
        if (sub === "bob") assert.deepEqual(checks, []);
        else assert.ok(checks.some(c => c.name === run.job_name && c.state === state && c.conclusion === conclusion));
      }
    }
  }

  const key = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const issuer = "https://oidc.fly.io/ci-org";
  const audience = "gitfacet-ci-test";
  let machine = "", app = "", workflowText = "";
  let run: CiRun;
  const socket = await listen(async (req, res) => {
    assert.equal(req.method, "POST");
    assert.equal(req.url, "/v1/tokens/oidc");
    assert.deepEqual(JSON.parse((await read(req)).toString()), { aud: audience });
    const now = Math.floor(Date.now() / 1000);
    const parts = [{ alg: "RS256", kid: "runner" }, { iss: issuer, aud: audience, app_name: app, machine_id: machine, exp: now + 60, nbf: now - 1 }];
    const signed = parts.map(p => Buffer.from(JSON.stringify(p)).toString("base64url")).join(".");
    res.end(signed + "." + sign("sha256", Buffer.from(signed), key.privateKey).toString("base64url"));
  }, join(root, "fly.sock"));
  // As on a real Fly Machine, the socket is root:root 0755 in the container: the runner user cannot
  // connect to it. A container changes the owner, because this process may not run as root.
  if (runnerImage) {
    chmodSync(socket, 0o755);
    execFileSync("docker", ["run", "--rm", "--network=none", "--platform", imagePlatform!, "--user=0",
      "--mount", "type=bind,src=" + socket + ",dst=/.fly/api", "--entrypoint=chown", runnerImage, "0:0", "/.fly/api"]);
  }
  const load = async (field: string, id: string) => (await pg.query<CiRun>("SELECT * FROM ci_runs WHERE " + field + "=$1", [id])).rows[0] ?? null;
  let received = "";
  const ciUrl = await listen(async (req, res) => {
    res.setHeader("Content-Type", "application/json");
    if (req.url === "/.well-known/jwks") {
      res.end(JSON.stringify({ keys: [{ ...key.publicKey.export({ format: "jwk" }), kid: "runner", alg: "RS256" }] }));
      return;
    }
    const input = JSON.parse((await read(req)).toString());
    if (req.url === "/api/internal/ci/claim") {
      const result = await claimCiJob({
        loadRun: id => load("job_id", id),
        loadMain: async () => ({ model, workflowText, workflowPath: ".gitfacet/ci.yaml", cloneUrl: gitUrl + "/repo", upstreamRepo: "ci/repo", machineId: "mch_ci" }),
        closeRefused: async () => assert.fail("claim unexpectedly refused"),
        consume: (...args) => db.withTransaction(tx => consumeCiRun(tx, ...args)),
        mintJwt: async (_, seconds, claims) => {
          assert.equal(seconds, 900);
          assert.equal(claims.ci_single_use, true);
          assert.equal(claims.ci_head_sha, head);
          return { token };
        },
        // The failing job runs in a production deployment that has no identity key.
        mintIdToken: (current, now) => current.job_name === "fail" ? claimIdToken(current, { issuer: "https://app.example.test", now }, { NODE_ENV: "production" }) : idToken,
        flyAudience: audience,
        oidc: { fetch: async (url, init) => {
          assert.equal(url, issuer + "/.well-known/jwks");
          return fetch(ciUrl + "/.well-known/jwks", init);
        } },
      }, input);
      await check("running");
      res.end(JSON.stringify(result));
    } else {
      assert.equal(req.url, "/api/internal/ci/callback");
      received = input.logs;
      const result = await callbackCiJob({
        loadRunningByHash: hash => load("callback_token_hash", hash),
        complete: (...args) => db.withTransaction(tx => completeCiRun(tx, ...args)),
      }, req.headers.authorization ?? null, input.conclusion, input.logs);
      res.end(JSON.stringify(result));
    }
  });

  // One Vault per app. Only the exact process bindings reach spawn's env.
  const pem = generateKeyPairSync("ec", { namedCurve: "secp384r1" }).privateKey
    .export({ format: "pem", type: "pkcs8" })
    .toString();
  // The first line is a prefix of the second one, and each line is masked on its own.
  const overlapping = "postgres\npostgres://app:password@db.internal:5432/app";
  const [short, long] = overlapping.split("\n");
  // Bytes of the long secret before the end of a 64 KiB block. From short.length to long.length - 1,
  // the block ends with the whole short secret and only a part of the long one.
  const straddling = [long.length, long.length - 1, 20, short.length + 1, short.length, short.length - 1, 1, 0];
  const vault = new Map([["ORPHAN", "unrelated"]]);
  const images: string[] = [];
  let execution: Promise<{ code: number | null; stderr: string }>;
  const apiUrl = await listen(async (req, res) => {
    assert.equal(req.headers.authorization, "Bearer test");
    const body = req.method === "POST" ? JSON.parse((await read(req)).toString()) : null;
    const base = "/v1/apps/" + app;
    if (req.url === "/v1/apps") {
      assert.equal(body.org_slug, "ci-org");
      if (app) { assert.equal(body.app_name, app); res.writeHead(422).end(); return; }
      app = body.app_name;
      res.writeHead(201).end();
    } else if (req.url === base) {
      res.end(JSON.stringify({ name: app, organization: { slug: "ci-org" } }));
    } else if (req.url === base + "/secrets/SSH_KEY") {
      vault.set("SSH_KEY", body.value);
      res.end(JSON.stringify({ version: 2 }));
    } else {
      assert.equal(req.url, base + "/machines");
      const { processes, env, image, auto_destroy, restart } = body.config;
      assert.deepEqual(processes, [{ name: "ci", ignore_app_secrets: true, secrets: [{ env_var: "SSH_KEY", name: "SSH_KEY" }] }]);
      assert.equal(body.skip_secrets, false);
      assert.equal(auto_destroy, true);
      assert.equal(restart.policy, "no");
      images.push(image);
      machine = randomUUID();
      const injected = Object.fromEntries(processes[0].secrets.map(({ env_var, name }) => [env_var, vault.get(name)]));
      // The first job starts without HOME, which a container runtime may not set.
      const noHome = images.length === 1;
      const childEnv = { ...env, ...injected, FLY_API_SOCKET: socket, PATH: process.env.PATH, ...(noHome ? {} : { HOME: root }) };
      assert.ok(!("ORPHAN" in childEnv));
      // The image is linux/amd64: leave it time to run emulated on an arm64 machine.
      const options = { cwd: mkdtempSync(join(root, "job-")), timeout: runnerImage ? 80000 : 20000 };
      // The optional Linux container pass uses the built image's actual non-root entrypoint.
      const child = runnerImage ? spawn("docker", [
        "run", "--rm", "--network=host", "--platform", imagePlatform!,
        "--mount", "type=bind,src=" + socket + ",dst=/.fly/api",
        ...Object.keys({ ...env, ...injected }).flatMap(key => ["-e", key]),
        ...(noHome ? ["--entrypoint", "env", runnerImage, "-u", "HOME", "/bin/bash", "-p", "/usr/local/bin/gitfacet-run"] : [runnerImage]),
      ], { ...options, env: { ...process.env, ...env, ...injected } }) : spawn("bash", [script], { ...options, env: childEnv });
      let stderr = "";
      child.stderr.on("data", data => { stderr += data; });
      execution = once(child, "close").then(([code]) => ({ code, stderr }));
      res.end(JSON.stringify({ id: machine }));
    }
  });
  for (const [version, name] of [["v1", "fail"], ["v2", "deploy"], ["v3", "linger"], ["v4", "overlap"]]) {
    const failing = name === "fail";
    const secret = failing ? pem : name === "overlap" ? overlapping : null;
    const commands = name === "overlap" ? `python3 -c '
import os, sys
short, long = os.environ["SSH_KEY"].splitlines()
out = ""
for block, before in enumerate(${JSON.stringify(straddling)}, 1):
    out = out.ljust(block * 65536 - before, ".") + long + "|"
sys.stdout.write(out + short)
'` : name === "linger" ? [
      // Both keep the job's output open. The second one runs as root, out of reach of the runner's signals.
      // Each one reports through its own pipe that it runs.
      "mkfifo user root",
      `sh -c 'echo BACKGROUND; echo >user; exec sleep ${lingering[0]}' &`,
      "read -r <user",
      ...(runnerImage ? [`sudo -n sh -c 'echo >root; exec sleep ${lingering[1]}' &`, "read -r <root"] : []),
      // Like `tee`, still has output to write when the shell exits.
      "exec > >(sleep 0.5; cat)",
      "echo LAST",
    ].join("\n") : failing ? '[[ $PATH == "$(printenv HOME)/.local/bin:"* ]]\n[[ ! -v GITFACET_ID_TOKEN ]] && echo NO_IDENTITY\nfalse\necho DEPLOY' : [
      '[[ ! -v ORPHAN && ! -v GITFACET_JOB_ID && ! -v CALLBACK_TOKEN && ! -v GITFACET_TOKEN ]]',
      '! (exec 3<&3) 2>/dev/null',
      '[[ $(cat source.txt) == pinned && $(git rev-parse HEAD) == ' + head + ' ]]',
      '[[ $(printf %s "$SSH_KEY" | sha256sum | cut -d" " -f1) == ' + sha(pem) + ' ]]',
      '[[ $(printf %s "$GREETING" | sha256sum | cut -d" " -f1) == ' + sha(jobEnv.GREETING) + ' && -v EMPTY && -z $EMPTY ]]',
      '[[ $(printf %s "$GITFACET_ID_TOKEN" | sha256sum | cut -d" " -f1) == ' + sha(idToken) + ' ]]',
      '[[ $PATH == "$HOME/.local/bin:"* ]]',
      // The toolchain that the published image promises to every job.
      ...(runnerImage ? [
        '[[ $(id -u):$(id -g) == 10001:10001 ]]', "sudo -n true",
        '[[ $(stat -c %u:%g:%a /.fly/api) == 0:0:755 && ! -w /.fly/api ]]', '[[ $(sudo -n id -u) == 0 ]]',
        '[[ $(node -v) =~ ^v24\\. ]]', "npm -v >/dev/null",
        // npm installs into ~/.local, or system-wide with sudo. No directory on the entrypoint's own PATH is writable.
        '[[ $(npm root -g) == "$HOME/.local/lib/node_modules" && -w $(npm root -g) && -w $HOME/.local/bin ]]',
        '[[ $(sudo -n npm root -g) == /usr/local/lib/node_modules ]]',
        'for dir in /usr/local/bin /usr/local/lib/node_modules $(tr : " " <<<"${PATH#*:}"); do [[ ! -w $dir ]]; done',
        "python3 --version >/dev/null", "pip3 install --no-index pip >/dev/null",
        "git --version >/dev/null",
      ] : []),
      'echo "$GITFACET_ID_TOKEN"',
      'printf %s "$SSH_KEY" >&2', 'echo ' + token, 'echo ' + basic, "echo OK",
      'python3 -c \'import os,sys; sys.stdout.write("A"*1048540 + os.environ["SSH_KEY"].splitlines()[1] + "B"*2000000)\'',
    ].join("\n");
    workflowText = JSON.stringify({ version: 1, jobs: { [name]: { on: ["pull_request"], as: "agent-ci", secrets_from: "prod", run: [commands],
      ...(failing ? {} : { runs_on: "managed:medium", env: jobEnv }) } } });
    const env = { FLY_CI_ORG: "ci-org", FLY_API_TOKEN: "test", FLY_CI_API_URL: apiUrl + "/v1",
      FLY_CI_OIDC_AUDIENCE: audience, FLY_CI_RUNNER_IMAGE: "ghcr.io/gitfacet/ci-runner:" + version };
    const cfg = parseFlyCiConfig(env);
    const client = createFlyCiClient(cfg);
    const runner = resolveRunnerTarget(workspace, repo, "prod", { org: null, installation_id: null }, env);
    const result = authorizeDispatch({
      model, job: parseCiWorkflow(".gitfacet/ci.yaml", workflowText, "").jobs[name],
      workflowDir: "", workspaceId: workspace, repoId: repo, ref: "topic", headSha: head,
      triggerEvent: "pull_request", triggerIdentity: "alice", runner, pr_number: 1,
      unmergedCommits: [head], branchPushers: [{ commit_sha: head, pusher_identity: "alice" }],
    });
    assert.ok(result.dispatched);
    run = result.run;
    const revoked = structuredClone(model);
    revoked.perms.prod.folder.secrets_ci = [];
    assert.notEqual(dispatchDigest(parseCiWorkflow(".gitfacet/ci.yaml", workflowText, "").jobs[name], revoked, "fly"), run.workflow_digest);
    await db.withTransaction(tx => insertCiRun(tx, run));
    await check("queued");
    await client.ensureApp(runner.repoName, runner.org);
    if (secret) await client.setSecret(app, "SSH_KEY", secret);
    const { machineId } = await client.launchMachine(app, {
      jobId: run.job_id, ciUrl, audience, allowlist: model.perms.prod.folder.secrets_ci!, noSecret: false, image: cfg.image,
    });
    await bindFlyMachine(db, run, machineId);
    const { code, stderr } = await execution!;
    if (failures.length) throw failures[0];
    assert.deepEqual({ name, code, stderr }, { name, code: failing ? 1 : 0, stderr: "" });
    await check("completed", failing ? "failure" : "success");
    let reads = 0;
    const deps = { loadMain: async () => model, list: async () => [], get: (id: string) => load("job_id", id),
      logs: async (r: CiRun) => { reads++; return readCiLogs(db, r.job_id); } };
    await assert.rejects(getCiRunLogs(deps, "bob", run.job_id), CiRunNotFound);
    assert.equal(reads, 0);
    const logs = Buffer.from(await getCiRunLogs(deps, "alice", run.job_id)).toString();
    assert.equal(logs, received);
    assert.doesNotMatch(logs, /DEPLOY/);
    if (failing) assert.equal(logs.trim(), "NO_IDENTITY");
    if (name === "linger") {
      assert.equal(logs, "BACKGROUND\nLAST\n");
      assert.deepEqual(lingering.filter(alive), []);
    }
    if (name === "overlap") assert.equal(logs.replace(/\.+/g, "."), ".[REDACTED]|".repeat(straddling.length) + "[REDACTED]");
    if (name === "deploy") {
      const secretLines = pem.trim().split("\n");
      for (const line of [...secretLines, token, basic, idToken]) assert.ok(!logs.includes(line));
      assert.ok(!logs.includes(secretLines[1].slice(0, 6)));
      assert.ok(Buffer.byteLength(logs, "utf8") <= 1048576);
      assert.ok((logs.match(/\[REDACTED\]/g)?.length ?? 0) >= secretLines.length + 2);
      assert.match(logs, /OK/);
    }
    await pg.exec("UPDATE ci_run_logs SET expires_at=now()");
    await assert.rejects(getCiRunLogs(deps, "alice", run.job_id), CiRunNotFound);
    await purgeCiLogs(db);
    assert.equal((await pg.query("SELECT 1 FROM ci_run_logs")).rows.length, 0);
  }
  assert.ok(packs >= 2);
  assert.deepEqual(images, ["v1", "v2", "v3", "v4"].map(version => "ghcr.io/gitfacet/ci-runner:" + version));
});
