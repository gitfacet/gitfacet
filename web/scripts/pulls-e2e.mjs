// Run from web/ after building Next, gfct and gitfacet-saas.
// Only the Git host, OIDC issuer and installation-token endpoint are fixtures.
import assert from "node:assert/strict";
import { createHash, createHmac, generateKeyPairSync, randomUUID, randomBytes } from "node:crypto";
import { spawn, execFile, execFileSync } from "node:child_process";
import { promisify } from "node:util";
import { createServer } from "node:http";
import { createServer as httpsServer } from "node:https";
import { mkdtempSync, mkdirSync, rmSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { once } from "node:events";
import pg from "pg";
import { hashPassword, symmetricEncrypt } from "better-auth/crypto";
import { SignJWT } from "jose";
import { migrate } from "../db/migrate-lib.mjs";

const url = new URL(process.env.PULL_TEST_DATABASE);
assert(["localhost", "127.0.0.1"].includes(url.hostname), "Use an isolated local test database");
const schema = "pull_" + randomBytes(8).toString("hex");
const admin = new pg.Client({ connectionString: url.href });
url.pathname = "/" + schema;
const db = new pg.Client({ connectionString: url.href });
const tmp = mkdtempSync(join(tmpdir(), "gfct-pr-"));
const children = [],
  servers = [];
const secret = randomBytes(32).toString("hex"),
  password = randomUUID();
const authSecret = randomBytes(32).toString("hex");
const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = { ...publicKey.export({ format: "jwk" }), alg: "RS256", kid: "fixture", use: "sig" };
const checkKey = randomBytes(32).toString("hex");
const storage = "r-" + "a".repeat(26);
const workspace = randomUUID(),
  repo = randomUUID(),
  other = randomUUID();
const address = "127.0.0.1";
async function listen(server) {
  servers.push(server);
  server.listen(0, address);
  await once(server, "listening");
  return server.address().port;
}
async function port() {
  const s = createServer();
  const n = await listen(s);
  s.close();
  return n;
}
async function start(cmd, args, env, ready) {
  const child = spawn(cmd, args, { env: { ...process.env, ...env }, stdio: ["ignore", "inherit", "inherit"] });
  children.push(child);
  for (let i = 0; i < 120; i++) {
    if (child.exitCode !== null) break;
    if (
      await fetch(ready)
        .then((r) => r.ok)
        .catch(() => false)
    )
      return;
    await new Promise((r) => setTimeout(r, 250));
  }
  throw Error("startup failed for " + cmd);
}
const git = (cwd, ...args) =>
  execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.test", ...args], {
    cwd,
    encoding: "utf8",
  }).trim();
const seed = join(tmp, "seed"),
  bare = join(tmp, "org/repo.git");
function commit(path, content) {
  writeFileSync(join(seed, path), content);
  git(seed, "add", path);
  git(seed, "commit", "-qm", "test edit");
}
async function token(name, aud, scope = "openid") {
  return new SignJWT({ email: name + "@example.test", email_verified: true, scope })
    .setProtectedHeader({ alg: "RS256", kid: "fixture" })
    .setIssuer(issuer)
    .setSubject("user_" + name)
    .setAudience(aud)
    .setIssuedAt()
    .setExpirationTime("30m")
    .sign(privateKey);
}
let issuer;
try {
  await admin.connect();
  await admin.query("CREATE DATABASE " + schema);
  await db.connect();
  await migrate(db, resolve("db/migrations"), () => {});
  await db.query(`INSERT INTO organization VALUES('org_Test','Test','acme',NULL,now(),NULL);
    INSERT INTO workspaces(id,org_id,slug,name) VALUES('${workspace}','org_Test','acme','Acme');
    INSERT INTO github_installations(installation_id,workspace_id,org_id,account_id,account_login,account_type,repository_selection,html_url,installed_by_user_id,installed_by_github_id,installed_by_github_login)
    VALUES(1,'${workspace}','org_Test',1,'org','Organization','all','https://example.test','user_fixture',1,'fixture');
    INSERT INTO workspace_repos(id,workspace_id,github_repo) VALUES('${repo}','${workspace}','org/repo'),('${other}','${workspace}','org/other'); UPDATE workspace_repos SET github_app_installation_id=1;`);
  await db.query(
    `UPDATE workspace_repos SET storage_provider='managed_github',repo_slug='handbook',github_app_installation_id=NULL,
    private=true,storage_org='org',storage_installation_id=1,storage_repo_name=$1,storage_repo_id=2,github_repo_id=2,
    github_repo='org/'||$1 WHERE id=$2`,
    [storage, other],
  );
  for (const name of ["alice", "bob"]) {
    const id = "user_" + name;
    await db.query(
      `INSERT INTO "user"(id,name,email,"emailVerified","createdAt","updatedAt") VALUES($1,$2,$3,true,now(),now())`,
      [id, name, name + "@example.test"],
    );
    await db.query(`INSERT INTO member VALUES ($1,'org_Test',$1,'member',now())`, [id]);
    await db.query(
      `INSERT INTO account(id,"accountId","providerId","userId",password,"createdAt","updatedAt") VALUES ($1,$1,'credential',$1,$2,now(),now())`,
      [id, await hashPassword(password)],
    );
  }
  await db.query(
    `INSERT INTO jwks (id,"publicKey","privateKey","createdAt",alg) VALUES ('fixture',$1,$2,now(),'RS256')`,
    [
      JSON.stringify(jwk),
      JSON.stringify(
        await symmetricEncrypt({ key: authSecret, data: JSON.stringify(privateKey.export({ format: "jwk" })) }),
      ),
    ],
  );
  mkdirSync(seed);
  for (const d of [".org", "eng", "secret"]) mkdirSync(join(seed, d));
  git(seed, "init", "-q", "-b", "main");
  writeFileSync(
    join(seed, ".org/identities.yaml"),
    "version: 3\nidentities:\n" +
      ["alice", "bob"]
        .map((n) => `  ${n}:\n    type: user\n    sub: user_${n}\n    email: ${n}@example.test\n`)
        .join(""),
  );
  writeFileSync(join(seed, ".permissions"), "version: 2\ngrants:\n  alice: admin\n  bob: read\n");
  writeFileSync(join(seed, "secret/.permissions"), "version: 2\ninherit: false\ngrants:\n  alice: admin\n");
  writeFileSync(join(seed, "secret/private"), "hidden\n");
  git(seed, "add", ".");
  commit("eng/doc", "before\n");
  git(tmp, "clone", "--bare", "-q", seed, bare);
  git(tmp, "clone", "--bare", "-q", seed, join(tmp, "org/" + storage + ".git"));
  git(bare, "config", "http.receivepack", "true");
  commit("eng/doc", "after\n");
  git(seed, "push", "-q", bare, "HEAD:docs");
  git(seed, "push", "-q", join(tmp, "org/" + storage + ".git"), "HEAD:docs");
  commit("secret/private", "edited\n");
  git(seed, "push", "-q", bare, "HEAD:mixed");
  const upstream = await listen(
    createServer(async (req, res) => {
      const u = new URL(req.url, "http://local");
      const body = [];
      for await (const part of req) body.push(part);
      const input = Buffer.concat(body);
      const out = execFileSync("git", ["http-backend"], {
        input,
        env: {
          PATH: process.env.PATH,
          GIT_PROJECT_ROOT: tmp,
          GIT_HTTP_EXPORT_ALL: "1",
          PATH_INFO: u.pathname,
          REQUEST_METHOD: req.method,
          QUERY_STRING: u.search.slice(1),
          CONTENT_LENGTH: String(input.length),
          CONTENT_TYPE: req.headers["content-type"] ?? "",
          REMOTE_USER: "fixture",
          HTTP_GIT_PROTOCOL: req.headers["git-protocol"] ?? "",
          HTTP_CONTENT_ENCODING: req.headers["content-encoding"] ?? "",
        },
      });
      const end = out.indexOf("\r\n\r\n");
      for (const header of out.subarray(0, end).toString().split("\r\n")) {
        const [k, v] = header.split(": ");
        if (k === "Status") res.statusCode = parseInt(v);
        else res.setHeader(k, v);
      }
      res.end(out.subarray(end + 4));
    }),
  );
  const key = join(tmp, "key"),
    cert = join(tmp, "cert");
  execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-keyout",
      key,
      "-out",
      cert,
      "-days",
      "1",
      "-subj",
      "/CN=localhost",
      "-addext",
      "subjectAltName=IP:127.0.0.1",
      "-addext",
      "basicConstraints=CA:FALSE",
    ],
    { stdio: "ignore" },
  );
  const tls = await listen(
    httpsServer({ key: readFileSync(key), cert: readFileSync(cert) }, (req, res) => {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify(req.url.endsWith("/jwks") ? { keys: [jwk] } : { issuer, jwks_uri: issuer + "/jwks" }));
    }),
  );
  const origin = "https://" + address + ":" + tls;
  issuer = origin + "/api/auth";
  const webPort = await port(),
    gwPort = await port(),
    web = "http://" + address + ":" + webPort,
    gateway = "http://" + address + ":" + gwPort;
  const control = await listen(
    createServer(async (req, res) => {
      if (req.url === "/api/health") {
        res.end("ok");
        return;
      }
      const parts = [];
      for await (const b of req) parts.push(b);
      const body = Buffer.concat(parts);
      res.setHeader("content-type", "application/json");
      if (req.url === "/api/internal/repo-token") {
        const { repo } = JSON.parse(body);
        res.end(
          JSON.stringify({
            repo,
            upstream_repo: repo === "acme/handbook" ? "org/" + storage : repo,
            workspace_id: workspace,
            workspace_slug: "acme",
            branch: "main",
            token: "fixture",
            expires_at: new Date(Date.now() + 3600000).toISOString(),
          }),
        );
        return;
      }
      // The gateway announces every accepted push to CI, including a branch deletion.
      if (req.url === "/api/internal/ci/dispatch") {
        res.end("{}");
        return;
      }
      assert.equal(req.url, "/api/internal/pulls");
      const r = await fetch(web + req.url, {
        method: "POST",
        headers: Object.fromEntries(
          Object.entries(req.headers).filter(
            ([k]) => k.startsWith("x-gitfacet") || ["authorization", "content-type"].includes(k),
          ),
        ),
        body,
      });
      res.statusCode = r.status;
      res.end(await r.text());
    }),
  );
  await start(
    process.execPath,
    [".next/standalone/web/server.js"],
    {
      PORT: String(webPort),
      HOSTNAME: address,
      DATABASE_URL: url.href,
      APP_URL: origin,
      BETTER_AUTH_URL: origin,
      BETTER_AUTH_SECRET: authSecret,
      ["GITFACET_CHECK_KEY_" + repo.replaceAll("-", "").toUpperCase()]: checkKey,
      INTERNAL_API_SECRET: secret,
      GITACL_GATEWAY_INTERNAL_URL: gateway,
      // Without it, Git requests would go to the hosted gateway.
      GITACL_PUBLIC_URL: gateway,
      GITHUB_STORAGE_MODE: "disabled",
    },
    web + "/api/health",
  );
  const launchGateway = (generation) =>
    start(
      "../server/target/debug/gitfacet-saas",
      [],
      {
        PUBLIC_URL: gateway,
        GITACL_LISTEN: address + ":" + gwPort,
        OIDC_ISSUER: issuer,
        OIDC_CLI_CLIENT_ID: "gfct",
        SSL_CERT_FILE: cert,
        GITACL_STATE_DIR: join(tmp, "state" + generation),
        GITACL_CACHE_DIR: join(tmp, "cache" + generation),
        INTERNAL_API_SECRET: secret,
        GITFACET_CONTROL_ALLOW_HTTP: "1",
        GITFACET_CONTROL_URL: "http://" + address + ":" + control,
        GITACL_UPSTREAM_URL: "http://" + address + ":" + upstream,
        RUST_LOG: "warn",
      },
      gateway + "/ready",
    );
  await launchGateway(1);
  const config = join(tmp, "config");
  mkdirSync(config, { mode: 0o700 });
  const profiles = {};
  for (const name of ["alice", "bob"])
    profiles[name] = {
      issuer,
      client_id: "gfct",
      id_token: await token(name, "gfct"),
      token_endpoint: issuer + "/token",
    };
  writeFileSync(join(config, "hosts.json"), JSON.stringify({ hosts: { [gateway]: { active: "alice", profiles } } }), {
    mode: 0o600,
  });
  git(seed, "remote", "add", "origin", gateway + "/acme/gh/org/repo.git");
  async function cli(name, ...args) {
    const result = await promisify(execFile)(resolve("../cli/target/debug/gfct"), ["pr", "--json", ...args], {
      cwd: seed,
      env: { ...process.env, GF_CONFIG_DIR: config, GF_PROFILE: name },
    }).catch((e) => e);
    return JSON.parse(result.stdout);
  }
  const clean = git(seed, "status", "--porcelain");
  assert.equal((await cli("bob", "create", "--source", "mixed", "--title", "Hidden")).error, "not_found");
  const created = await cli("alice", "create", "--source", "mixed", "--title", "Mixed conversation");
  assert.equal(created.number, 1, JSON.stringify(created));
  assert.deepEqual(await cli("bob", "view", "1"), await cli("bob", "view", "404"));
  const doc = await cli("alice", "create", "--source", "docs", "--title", "Docs");
  assert.equal(doc.number, 2);
  assert.deepEqual(
    (await cli("bob", "list")).items.map((x) => x.number),
    [2],
  );
  assert.ok(
    (
      await cli(
        "bob",
        "comment",
        "2",
        "--body",
        "Looks good",
        "--revision",
        doc.revision,
        "--path",
        "eng/doc",
        "--side",
        "new",
        "--line",
        "1",
      )
    ).id,
  );
  const api = "/api/v1/workspaces/acme/repos/" + repo + "/pulls";
  const signIn = await fetch(web + "/api/auth/sign-in/email", {
    method: "POST",
    headers: { origin, "content-type": "application/json" },
    body: JSON.stringify({ email: "bob@example.test", password }),
  });
  assert.equal(signIn.status, 200);
  const cookie = signIn.headers
    .getSetCookie()
    .map((c) => c.split(";")[0])
    .join("; ");
  const get = (path) => fetch(web + path, { headers: { cookie, origin } });
  assert.equal((await get(api + "/1")).status, 404);
  assert.equal((await get(api + "/2")).status, 200);
  const page = await (await get("/acme/gh/org/repo/pulls/2")).text();
  assert.ok(page.includes("Looks good") && !page.includes("Mixed conversation"));
  assert.equal((await (await get(api.replace(repo, other))).json()).total, 0);
  const post = (path, input, from = origin) =>
    fetch(web + path, {
      method: "POST",
      headers: { cookie, origin: from, "content-type": "application/json" },
      body: JSON.stringify(input),
    });
  const managed = api.replace(repo, other);
  const request = { source: "docs", title: "My handbook" };
  assert.equal((await post(managed, request, "https://wrong.test")).status, 403);
  assert.equal((await post(managed, { ...request, opener: "user_alice" })).status, 400);
  const partial = await (await post(managed, request)).json();
  assert.equal(partial.number, 1, JSON.stringify(partial));
  assert.equal((await (await get(managed + "/1")).json()).opener, "user_bob");
  assert.ok((await (await get("/acme/handbook/pulls")).text()).includes("My handbook"));
  const send = async (method, path, input, from = origin) => {
    const r = await fetch(web + path, {
      method,
      headers: { cookie, origin: from, ...(input ? { "content-type": "application/json" } : {}) },
      ...(input ? { body: JSON.stringify(input) } : {}),
    });
    return { status: r.status, body: await r.json() };
  };
  assert.equal((await send("PATCH", managed + "/1", { title: "Forged" }, "https://wrong.test")).status, 403);
  assert.equal((await send("DELETE", managed + "/1/reviewers/user_alice", undefined, "https://wrong.test")).status, 403);
  assert.equal((await send("PATCH", managed + "/1", { title: "Renamed handbook" })).status, 200);
  assert.equal((await send("POST", managed + "/1/convert-to-draft", {})).body.draft, true);
  assert.deepEqual((await send("POST", managed + "/1/reviewers", { reviewer: "alice@example.test" })).body, {
    reviewer: "user_alice",
    requested: true,
  });
  assert.deepEqual(await send("POST", managed + "/1/reviewers", { reviewer: "nobody@example.test" }), {
    status: 400,
    body: { error: "reviewer_unavailable" },
  });
  const threadRoot = await send("POST", managed + "/1/comments", {
    revision: partial.revision,
    body: "Why this word?",
    path: "eng/doc",
    side: "new",
    line: 1,
  });
  const threadPath = managed + "/1/comments/" + threadRoot.body.id;
  assert.equal(
    (
      await send("POST", managed + "/1/comments", {
        revision: partial.revision,
        body: "It is clearer",
        parent_comment_id: threadRoot.body.id,
      })
    ).status,
    200,
  );
  assert.equal((await send("POST", threadPath + "/resolve", { comment_id: threadRoot.body.id })).status, 400);
  assert.equal((await send("POST", threadPath + "/resolve", {})).body.resolved_by, "user_bob");
  assert.equal((await (await get(managed + "?author=@me&draft=true&reviewer=user_alice")).json()).total, 1);
  const draftPage = await (await get("/acme/handbook/pulls/1")).text();
  for (const text of ["Renamed handbook", "It is clearer", "Reopen thread", "user_alice", "Ready for review"])
    assert.ok(draftPage.includes(text), text);
  assert.equal((await send("DELETE", managed + "/1/reviewers/user_alice")).status, 200);
  assert.deepEqual((await (await get(managed + "/1")).json()).reviewers, []);
  assert.equal((await send("POST", managed + "/1/ready", {})).body.draft, false);
  // Bob cannot learn anything about, or act on, a request that includes a file hidden from him.
  for (const [method, path, input] of [
    ["PATCH", "", { title: "Mine" }],
    ["POST", "/ready", {}],
    ["POST", "/reviewers", { reviewer: "user_alice" }],
    ["DELETE", "/reviewers/user_alice"],
    ["POST", "/comments/" + threadRoot.body.id + "/resolve", {}],
  ])
    assert.deepEqual(await send(method, api + "/1" + path, input), await send(method, api + "/999" + path, input));
  assert.deepEqual(await cli("alice", "reviewer", "add", "1", "bob@example.test"), { error: "reviewer_unavailable" });
  assert.equal((await post(managed + "/1/close", { revision: partial.revision })).status, 200);
  assert.equal((await post(managed + "/1/comments", { revision: partial.revision, body: "late" })).status, 409);
  const managedBare = join(tmp, "org/" + storage + ".git");
  git(managedBare, "branch", "-D", "docs");
  const oldGateway = children.at(-1);
  const stopped = once(oldGateway, "exit");
  oldGateway.kill();
  await stopped;
  await launchGateway(2);
  assert.equal((await (await get(managed + "/1/diff")).json()).files[0].path, "eng/doc");
  git(bare, "branch", "-f", "mixed", "docs");
  assert.equal((await get(api + "/1")).status, 404);
  assert.equal((await cli("alice", "view", "1")).title, "Mixed conversation");
  git(seed, "push", "-q", bare, "HEAD:mixed");
  created.revision = (await cli("alice", "view", "1")).revision;
  assert.equal((await (await get(api + "?q=Mixed")).json()).total, 0);
  assert.equal((await (await get(api + "?q=Looks")).json()).total, 1);
  for (const child of ["", "/comments", "/reviews", "/diff", "/checks"]) {
    const hidden = await get(api + "/1" + child),
      absent = await get(api + "/999" + child);
    assert.equal(hidden.status, 404);
    assert.match(hidden.headers.get("cache-control"), /no-store/);
    assert.equal(await hidden.text(), await absent.text());
  }
  assert.equal(
    (
      await post(api + "/2/comments", {
        revision: doc.revision,
        body: "outside diff",
        path: "eng/doc",
        side: "old",
        line: 9,
      })
    ).status,
    400,
  );
  assert.equal(
    (
      await post(api + "/2/comments", {
        revision: doc.revision,
        body: "old line",
        path: "eng/doc",
        side: "old",
        line: 1,
      })
    ).status,
    200,
  );
  const {
    rows: [{ evidence }],
  } = await db.query("SELECT evidence FROM pull_revisions WHERE revision=$1", [doc.revision]);
  const checkPath = "/api/internal/check-runs/" + repo;
  async function record(run, key = checkKey) {
    const body = JSON.stringify({ number: 2, run });
    const nonce = randomUUID(),
      ts = String(Math.floor(Date.now() / 1000));
    const hash = createHash("sha256").update(body).digest("hex");
    const signature = createHmac("sha256", key).update(["POST", checkPath, ts, nonce, hash].join("\n")).digest("hex");
    const response = await fetch(web + checkPath, {
      method: "POST",
      headers: {
        authorization: "Bearer " + key,
        "content-type": "application/json",
        "x-gitfacet-timestamp": ts,
        "x-gitfacet-nonce": nonce,
        "x-gitfacet-signature": "sha256=" + signature,
      },
      body,
    });
    return response.status;
  }
  const run = { revision: doc.revision, key: "build-1", name: "Build", state: "queued", inputs: evidence };
  assert.equal(await record(run, secret), 401);
  assert.equal(await record({ ...run, opener: "user_bob" }), 400);
  const wide = structuredClone(run);
  wide.key = "wide";
  wide.name = "Private build";
  wide.inputs.images[evidence.base].push("secret/private");
  assert.equal(await record(wide), 200);
  assert.equal(await record(run), 200);
  assert.equal(await record({ ...run, state: "running" }), 200);
  assert.equal(await record(run), 409);
  assert.equal((await cli("alice", "checks", "2")).length, 2);
  assert.deepEqual(
    (await cli("bob", "checks", "2")).map((r) => r.name),
    ["Build"],
  );
  async function mcp(scope, name, args) {
    const response = await fetch(web + "/acme/mcp", {
      method: "POST",
      headers: {
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
        authorization: "Bearer " + (await token("bob", origin + "/acme/mcp", scope)),
      },
      body: JSON.stringify({
        id: 1,
        jsonrpc: "2.0",
        method: name ? "tools/call" : "tools/list",
        params: name ? { name, arguments: { repo: "org/repo", ...args } } : {},
      }),
    });
    return response.json();
  }
  assert.equal((await mcp("openid", "pr_view", { number: 1 })).result.isError, true);
  const readTools = (await mcp("openid")).result.tools;
  assert.ok(readTools.some((t) => t.name === "pr_view"));
  assert.ok(readTools.every((t) => t.annotations.readOnlyHint && t.name !== "pr_merge"));
  const writeTools = (await mcp("openid pulls:write")).result.tools;
  const mergeTool = writeTools.find((t) => t.name === "pr_merge");
  assert.ok(!mergeTool.annotations.readOnlyHint && mergeTool.annotations.destructiveHint);
  const review = { number: 2, opinion: "approve", revision: doc.revision };
  const denied = await mcp("openid", "pr_review", review);
  assert.ok(denied.error || denied.result.isError);
  assert.ok((await mcp("openid pulls:write", "pr_review", review)).result.content[0].text.includes("id"));
  git(seed, "checkout", "-q", "-B", "new-doc", "HEAD~1");
  commit("eng/doc", "newer\n");
  git(seed, "push", "-q", bare, "HEAD:docs");
  const current = await cli("bob", "view", "2");
  assert.notEqual(current.revision, doc.revision);
  assert.ok(current.feedback.every((f) => f.outdated));
  assert.equal(
    (await cli("bob", "comment", "2", "--body", "late", "--revision", doc.revision)).error,
    "revision_conflict",
  );
  assert.equal(await record({ ...run, revision: current.revision }), 409);
  const completion = { ...run, state: "completed", conclusion: "success" };
  assert.equal(await record(completion), 200);
  assert.equal(await record(completion), 200);
  assert.equal(await record({ ...completion, conclusion: "failure" }), 409);
  assert.deepEqual(await cli("bob", "checks", "2"), []);
  assert.equal(git(seed, "status", "--porcelain"), clean);
  assert.equal(
    (await cli("alice", "merge", "1", "--revision", created.revision, "--strategy", "merge")).error,
    "merge_refused",
  );
  assert.equal(
    (await cli("alice", "merge", "1", "--revision", created.revision, "--strategy", "squash")).error,
    "merge_refused",
  );
  assert.equal(
    (await cli("alice", "merge", "1", "--revision", created.revision, "--strategy", "rebase")).state,
    "merged",
  );
  assert.equal(git(bare, "show", "main:secret/private"), "edited");
  assert.equal((await get(api + "/1")).status, 404);
  // Merging with a real branch deletion, as an admin, through the gateway.
  git(seed, "fetch", "-q", bare, "main");
  git(seed, "checkout", "-q", "-B", "cleanup", "FETCH_HEAD");
  commit("eng/extra", "extra\n");
  git(seed, "push", "-q", bare, "HEAD:cleanup");
  const cleanup = await cli("alice", "create", "--source", "cleanup", "--title", "Clean up", "--draft");
  const mergeCleanup = () =>
    cli("alice", "merge", String(cleanup.number), "--revision", cleanup.revision, "--strategy", "squash", "--delete-branch");
  assert.equal((await mergeCleanup()).error, "draft_pr");
  assert.equal((await cli("alice", "ready", String(cleanup.number))).draft, false);
  assert.equal((await cli("alice", "edit", String(cleanup.number), "--title", "Cleaned up")).title, "Cleaned up");
  await db.query(
    `INSERT INTO pull_merge_protections(workspace_id,repo_id,enabled,protected_paths,require_third_party_approval,require_green_ci,required_approvals,updated_by)
     VALUES ($1,$2,true,'[]',false,false,1,'fixture')`,
    [workspace, repo],
  );
  assert.equal((await mergeCleanup()).error, "required_approvals_missing");
  assert.ok((await cli("bob", "review", String(cleanup.number), "--revision", cleanup.revision, "--opinion", "approve")).id);
  assert.deepEqual(await mergeCleanup(), { state: "merged", source_branch_deleted: true });
  assert.equal(git(bare, "show", "main:eng/extra"), "extra");
  assert.equal(git(bare, "for-each-ref", "refs/heads/cleanup"), "");
  git(seed, "checkout", "-q", "-B", "policy", "HEAD~1");
  git(seed, "fetch", "-q", bare, "main");
  git(seed, "reset", "-q", "--hard", "FETCH_HEAD");
  commit(".permissions", "version: 2\ngrants:\n  alice: admin\n");
  git(seed, "push", "-q", bare, "HEAD:main");
  assert.equal((await get(api + "/2")).status, 404);
  await db.query("DELETE FROM member WHERE \"userId\"='user_alice'");
  assert.equal(await record(completion), 404);
  await db.query("UPDATE workspace_repos SET enabled=false WHERE id=$1", [other]);
  assert.equal((await get(managed + "/1")).status, 404);
  console.log("Native PR E2E passed");
} finally {
  for (const child of children) child.kill();
  for (const server of servers) {
    server.closeAllConnections();
    server.close();
  }
  await db.end();
  await admin.query("DROP DATABASE IF EXISTS " + schema + " WITH (FORCE)");
  await admin.end();
  rmSync(tmp, { recursive: true, force: true });
}
