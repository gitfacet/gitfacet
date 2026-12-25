// Webhooks, audit log and service-account secrets of the /api/v1 control plane (lib/testing/api-v1.ts).
// GitHub is a fake `fetch`, and every host name resolves to a private address: nothing leaves the process.
import assert from "node:assert/strict";
import { generateKeyPairSync, randomUUID } from "node:crypto";
import { registerHooks } from "node:module";
import test, { after, afterEach, before } from "node:test";
import { hashAuditIp } from "./audit-log.ts";
import { hashSecret, MAX_SECRETS } from "./client-credentials.ts";
import { ORIGIN, addMember, addUser, addWorkspace, api, count, pg, rows, sessionCookie, sign, tokenFor, unique } from "./testing/api-v1.ts";

const GITHUB = "https://github.example.test";
const SHA = "a".repeat(40);
const files: Record<string, string> = {
  ".permissions": 'version: 2\ngrants:\n  "@all": read\n  root: admin\n',
  ".org/identities.yaml": [
    "version: 3", "identities:",
    "  root:", "    email: root@example.com",
    "  owner:", "    sub: user_owner",
    "  other:", "    sub: user_other",
    "  agent-ci:", "    type: service", "    owner: owner", "    sub: mch_ci",
    // Declared here, but registered for no repository of ours.
    "  agent-stray:", "    type: service", "    owner: owner", "    sub: mch_stray", "",
  ].join("\n"),
};

const dns = registerHooks({
  resolve: (specifier, context, next) =>
    specifier === "node:dns/promises"
      ? { shortCircuit: true, url: `data:text/javascript,${encodeURIComponent('export const lookup = async () => [{ address: "10.0.0.7", family: 4 }];')}` }
      : next(specifier, context),
});
const realFetch = globalThis.fetch;
let githubDown = false;

const github: typeof fetch = async (input) => {
  const url = new URL(String(input));
  assert.equal(url.origin, GITHUB, `unexpected request to ${url.origin}`);
  if (githubDown) return new Response("", { status: 502 });
  if (url.pathname === "/app/installations/7/access_tokens") return Response.json({ token: "ghs_test", expires_at: new Date(Date.now() + 3_600_000).toISOString() }, { status: 201 });
  const path = url.pathname.replace(/^\/repos\/acme\/brain\//, "");
  if (path === "commits/main") return new Response(SHA);
  if (path === `git/trees/${SHA}`) return Response.json({ truncated: false, tree: [{ path: ".org", type: "tree" }, ...Object.keys(files).map((p) => ({ path: p, type: "blob" }))] });
  const file = files[path.replace(/^contents\//, "")];
  return new Response(file ?? "", { status: file ? 200 : 404 });
};

const WS = "/workspaces/acme";
const repoId = randomUUID();
const foreignRepo = randomUUID();
const secretsOf = (account: string, repo = repoId, workspace = WS) => `${workspace}/repos/${repo}/service-accounts/${account}/secrets`;
const SECRETS = secretsOf("agent-ci");
const HOOK = { url: "https://hooks.example.com/in?key=s3cr3t", as_identity: "agent-ci", events: ["push"] };

before(async () => {
  globalThis.fetch = github;
  Object.assign(process.env, { GITHUB_API_URL: GITHUB, GITHUB_APP_ID: "1", GITHUB_APP_PRIVATE_KEY: generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" }) });
  for (const slug of ["acme", "beta"]) await addWorkspace(slug);
  // `boss` administers acme but is absent from the repository's directory; `root` is the opposite.
  for (const [name, org, role] of [["boss", "org_acme", "admin"], ["root", "org_acme", "member"], ["owner", "org_acme", "member"], ["other", "org_acme", "member"], ["alien", "org_beta", "owner"]]) {
    await addMember((await addUser(name)).id, org, role);
  }
  for (const [n, id, slug, repo] of [[7, repoId, "acme", "acme/brain"], [8, foreignRepo, "beta", "beta/brain"]] as const) {
    await pg.query(
      `INSERT INTO github_installations (installation_id, workspace_id, org_id, account_id, account_login, account_type, repository_selection, html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login)
       SELECT $1, id, org_id, $1, slug, 'Organization', 'all', 'https://github.example.test', 'user_boss', 1, 'boss' FROM workspaces WHERE slug = $2`,
      [n, slug],
    );
    await pg.query(
      "INSERT INTO workspace_repos (id, workspace_id, github_repo, github_app_installation_id, github_repo_id) SELECT $1, id, $3, $4, $4 FROM workspaces WHERE slug = $2",
      [id, slug, repo, n],
    );
  }
  await pg.query("INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id, client_id) SELECT 'mch_ci', workspace_id, id, $2 FROM workspace_repos WHERE id = $1", [repoId, `gfc_${"1".repeat(32)}`]);
});
after(() => {
  dns.deregister();
  globalThis.fetch = realFetch;
  for (const key of ["GITHUB_API_URL", "GITHUB_APP_ID", "GITHUB_APP_PRIVATE_KEY"]) delete process.env[key];
});

// A test that fails halfway leaves no webhook to the next one.
afterEach(async () => {
  await pg.exec("DELETE FROM workspace_webhooks");
});

const as = (name: string) => tokenFor(`user_${name}`);
/** The only audit event of `action` on a resource. Found by name, not by date: two events can share a timestamp. */
async function audited(action: string, resourceId: string) {
  const found = await rows<{ actor_id: string; resource_type: string; metadata: Record<string, unknown> }>("SELECT actor_id, resource_type, metadata FROM workspace_audit_events WHERE action = $1 AND resource_id = $2", [action, resourceId]);
  assert.equal(found.length, 1, `${action} logged once`);
  return found[0];
}

const ADMIN_ROUTES: [method: string, path: string, body?: unknown][] = [
  ["GET", "/webhooks"], ["POST", "/webhooks", HOOK],
  ["GET", `/webhooks/${randomUUID()}`], ["PATCH", `/webhooks/${randomUUID()}`, { enabled: false }], ["DELETE", `/webhooks/${randomUUID()}`],
  ["GET", `/webhooks/${randomUUID()}/deliveries`], ["POST", `/webhooks/${randomUUID()}/deliveries`, { action: "test" }],
  ["GET", "/audit-log"], ["GET", "/audit-log?format=csv"],
];
const SECRET_ROUTES: [method: string, body?: unknown][] = [["GET"], ["POST", { name: "ci" }], ["DELETE", { secretId: randomUUID() }]];
const EVERY_ROUTE: [method: string, path: string, body?: unknown][] = [
  ...ADMIN_ROUTES.map(([method, path, body]): [string, string, unknown] => [method, `${WS}${path}`, body]),
  ...SECRET_ROUTES.map(([method, body]): [string, string, unknown] => [method, SECRETS, body]),
];

// ---------------------------------------------------------------------------
// Who gets in.
// ---------------------------------------------------------------------------

test("a session cookie alone opens none of these routes, and a token for something else neither", async () => {
  const cookie = await sessionCookie("boss@example.com");
  const gitToken = await sign({ sub: "user_boss", aud: "gfct", email: "boss@example.com", email_verified: true });
  for (const [method, path, body] of EVERY_ROUTE) {
    for (const options of [{ headers: { cookie, origin: ORIGIN } }, { token: gitToken }]) {
      const res = await api(method, path, { ...options, body });
      assert.deepEqual([res.status, res.body.error], [401, "unauthorized"], `${method} ${path}`);
      assert.equal(res.headers.get("www-authenticate"), "Bearer");
    }
  }
});

test("a cookie sent along changes nothing: the bearer token decides", async () => {
  const cookie = await sessionCookie("boss@example.com");
  const res = await api("GET", `${WS}/webhooks`, { token: await as("other"), headers: { cookie, origin: ORIGIN } });
  assert.deepEqual([res.status, res.body.error], [403, "not_admin"]);
});

test("an onboarding token is refused, even for an admin", async () => {
  const token = await tokenFor("user_boss", "onboarding");
  for (const [method, path, body] of EVERY_ROUTE) {
    const res = await api(method, path, { token, body });
    assert.deepEqual([res.status, res.body.error], [403, "insufficient_scope"], `${method} ${path}`);
  }
});

test("someone outside the workspace gets the answer of a missing workspace, on every route", async () => {
  const token = await as("alien");
  for (const [method, path, body] of EVERY_ROUTE) {
    const outside = await api(method, path, { token, body });
    const missing = await api(method, path.replace(WS, "/workspaces/nowhere"), { token, body });
    assert.deepEqual([outside.status, outside.body], [404, { error: "not_found" }], `${method} ${path}`);
    assert.deepEqual([missing.status, missing.body], [outside.status, outside.body]);
  }
});

test("a member who is no admin gets 403 on the workspace routes, whatever they send", async () => {
  const token = await as("root");
  for (const [method, path, body] of ADMIN_ROUTES) {
    for (const sent of body ? [body, { nonsense: 1 }, []] : [undefined]) {
      const res = await api(method, `${WS}${path}`, { token, body: sent });
      assert.deepEqual([res.status, res.body], [403, { error: "not_admin" }], `${method} ${path}`);
    }
  }
  assert.equal(await count("workspace_webhooks"), 0);
});

test("the role is read again on every call", async () => {
  const { id } = await addUser(unique("temp"));
  await addMember(id, "org_acme", "admin");
  const token = await tokenFor(id);
  assert.equal((await api("GET", `${WS}/audit-log`, { token })).status, 200);
  await pg.query(`UPDATE "member" SET role = 'member' WHERE "userId" = $1`, [id]);
  assert.equal((await api("GET", `${WS}/audit-log`, { token })).status, 403);
  await pg.query(`DELETE FROM "member" WHERE "userId" = $1`, [id]);
  assert.equal((await api("GET", `${WS}/audit-log`, { token })).status, 404);
});

test("every answer is private to the token and never stored", async () => {
  const [boss, owner] = [await as("boss"), await as("owner")];
  for (const res of [
    await api("GET", `${WS}/webhooks`, { token: boss }),
    await api("GET", `${WS}/audit-log`, { token: boss }),
    await api("GET", `${WS}/audit-log?format=csv`, { token: boss }),
    await api("GET", `${WS}/audit-log?limit=0`, { token: boss }),
    await api("GET", SECRETS, { token: owner }),
    await api("GET", secretsOf("agent-nobody"), { token: owner }),
    await api("GET", secretsOf("agent-ci", randomUUID()), { token: owner }),
  ]) {
    assert.equal(res.headers.get("cache-control"), "no-store");
    assert.equal(res.headers.get("vary"), "Authorization");
  }
});

// ---------------------------------------------------------------------------
// Webhooks.
// ---------------------------------------------------------------------------

test("webhooks: create, read, change and delete, each change logged without the secret", async () => {
  const token = await as("boss");
  const created = await api("POST", `${WS}/webhooks`, { token, body: { ...HOOK, repo_id: repoId } });
  assert.equal(created.status, 201, created.text);
  const { webhook, secret } = created.body;
  assert.match(secret, /^whsec_[A-Za-z0-9_-]{43}$/);
  assert.deepEqual(
    [webhook.url, webhook.as_identity, webhook.events, webhook.repo_id, webhook.enabled, webhook.created_by],
    [HOOK.url, "agent-ci", ["push"], repoId, true, "user_boss"],
  );
  const logged = await audited("webhook.created", webhook.id);
  assert.deepEqual([logged.actor_id, logged.resource_type], ["user_boss", "webhook"]);
  assert.doesNotMatch(JSON.stringify(logged), /whsec_|s3cr3t/);

  const path = `${WS}/webhooks/${webhook.id}`;
  const [list, one] = [await api("GET", `${WS}/webhooks`, { token }), await api("GET", path, { token })];
  assert.deepEqual([list.body, one.body], [{ webhooks: [webhook] }, { webhook }]);
  assert.ok(!(list.text + one.text).includes(secret), "the secret is only in the first answer");

  const updated = await api("PATCH", path, { token, body: { events: ["ci_run", "push"], enabled: false, repo_id: null } });
  assert.equal(updated.status, 200, updated.text);
  assert.deepEqual([updated.body.webhook.events, updated.body.webhook.enabled, updated.body.webhook.repo_id], [["push", "ci_run"], false, null]);
  const { changed } = (await audited("webhook.updated", webhook.id)).metadata as { changed: string[] };
  assert.deepEqual(changed.sort(), ["enabled", "events", "repo_id"]);

  assert.equal((await api("DELETE", path, { token })).status, 200);
  await audited("webhook.deleted", webhook.id);
  for (const method of ["GET", "DELETE"]) assert.equal((await api(method, path, { token })).status, 404);
  assert.deepEqual((await api("GET", `${WS}/webhooks`, { token })).body, { webhooks: [] });
});

test("webhooks: what cannot be used is refused and changes nothing", async () => {
  const token = await as("boss");
  const before = await count("workspace_audit_events");
  for (const [body, status, error] of [
    [{ ...HOOK, url: "http://hooks.example.com" }, 400, "invalid_url"],
    [{ ...HOOK, url: "https://169.254.169.254/" }, 400, "address_blocked"],
    [{ ...HOOK, events: ["everything"] }, 400, "invalid_request"],
    [{ ...HOOK, as_identity: "boss" }, 400, "invalid_request"],
    [{ ...HOOK, secret: "mine" }, 400, "invalid_request"],
    [{ ...HOOK, repo_id: foreignRepo }, 404, "not_found"],
    [[HOOK], 400, "invalid_request"],
    [{ ...HOOK, url: `https://hooks.example.com/${"x".repeat(17_000)}` }, 400, "invalid_request"],
  ] as const) {
    const res = await api("POST", `${WS}/webhooks`, { token, body });
    assert.deepEqual([res.status, res.body.error], [status, error], JSON.stringify(body).slice(0, 200));
  }
  assert.deepEqual([await count("workspace_webhooks"), await count("workspace_audit_events")], [0, before]);
});

test("webhooks: another workspace's are out of reach", async () => {
  const theirs = (await api("POST", "/workspaces/beta/webhooks", { token: await as("alien"), body: HOOK })).body.webhook.id;
  const token = await as("boss");
  for (const [method, path, body] of [["GET", ""], ["PATCH", "", { enabled: false }], ["DELETE", ""], ["GET", "/deliveries"], ["POST", "/deliveries", { action: "test" }]] as const) {
    const res = await api(method, `${WS}/webhooks/${theirs}${path}`, { token, body });
    assert.deepEqual([res.status, res.body], [404, { error: "not_found" }], `${method} ${path}`);
  }
  assert.equal(await count("workspace_webhooks WHERE id = $1 AND enabled", [theirs]), 1);
});

test("webhooks: test and redelivery go through the address check and appear in the history", async () => {
  const token = await as("boss");
  const { id } = (await api("POST", `${WS}/webhooks`, { token, body: HOOK })).body.webhook;
  const path = `${WS}/webhooks/${id}/deliveries`;
  assert.deepEqual((await api("GET", path, { token })).body, { deliveries: [] });

  const sent = await api("POST", path, { token, body: { action: "test" } });
  assert.equal(sent.status, 200, sent.text);
  const { delivery } = sent.body;
  assert.deepEqual([delivery.event, delivery.status, delivery.error, delivery.http_status], ["ping", "failed", "address_blocked", null]);
  await audited("webhook.tested", id);

  const again = await api("POST", path, { token, body: { action: "redeliver", id: delivery.id } });
  assert.equal(again.status, 200, again.text);
  assert.notEqual(again.body.delivery.id, delivery.id);
  assert.equal(again.body.delivery.delivery_id, delivery.delivery_id);
  await audited("webhook.redelivered", id);
  const byId = (a: { id: string }, b: { id: string }) => a.id.localeCompare(b.id);
  assert.deepEqual((await api("GET", path, { token })).body.deliveries.sort(byId), [again.body.delivery, delivery].sort(byId));

  assert.equal((await api("POST", path, { token, body: { action: "redeliver", id: randomUUID() } })).status, 404);
  for (const body of [{}, { action: "redeliver" }, { action: "resend" }]) assert.equal((await api("POST", path, { token, body })).status, 400);
});

test("webhooks: every change is logged with the address of the caller", async () => {
  const ip = "203.0.113.9";
  process.env.GITFACET_TRUST_RAILWAY_PROXY = "1";
  try {
    const call = async (method: string, path: string, body?: unknown) => {
      const res = await api(method, `${WS}/webhooks${path}`, { token: await as("boss"), body, headers: { "x-real-ip": ip } });
      assert.ok(res.status < 300, res.text);
      return res.body;
    };
    const { id } = (await call("POST", "", HOOK)).webhook;
    const { delivery } = await call("POST", `/${id}/deliveries`, { action: "test" });
    await call("POST", `/${id}/deliveries`, { action: "redeliver", id: delivery.id });
    await call("PATCH", `/${id}`, { enabled: false });
    await call("DELETE", `/${id}`);
    const expected = hashAuditIp(ip, process.env.BETTER_AUTH_SECRET);
    assert.ok(expected);
    assert.deepEqual(
      await rows("SELECT action, ip_hash FROM workspace_audit_events WHERE resource_id = $1 ORDER BY action", [id]),
      ["created", "deleted", "redelivered", "tested", "updated"].map((done) => ({ action: `webhook.${done}`, ip_hash: expected })),
    );
  } finally {
    delete process.env.GITFACET_TRUST_RAILWAY_PROXY;
  }
});

// ---------------------------------------------------------------------------
// Audit log.
// ---------------------------------------------------------------------------

test("audit log: filters, pages and CSV, for this workspace only", async () => {
  // The log is append-only: a workspace of its own holds known events and no other.
  await addMember("user_boss", await addWorkspace("audited"), "admin");
  const token = await as("boss");
  const path = "/workspaces/audited/audit-log";
  for (const [slug, i, actor, action, type] of [
    ["audited", 1, "user_boss", "webhook.created", "webhook"], ["audited", 2, "user_root", "member.joined", "member"],
    ["audited", 3, "user_boss", "webhook.deleted", "webhook"], ["beta", 4, "user_alien", "webhook.created", "webhook"],
  ] as const) {
    await pg.query(
      `INSERT INTO workspace_audit_events (workspace_id, actor_id, actor_type, action, resource_type, resource_id, created_at)
       SELECT id, $2, 'user', $3, $4, $5, $6 FROM workspaces WHERE slug = $1`,
      [slug, actor, action, type, `r${i}`, `2026-01-0${i}T12:00:00.123456Z`],
    );
  }
  const read = async (query = "") => {
    const res = await api("GET", `${path}${query}`, { token });
    assert.equal(res.status, 200, res.text);
    return res.body as { events: { resource_id: string }[]; next_cursor: string | null };
  };
  const ids = async (query?: string) => (await read(query)).events.map((e) => e.resource_id);
  assert.deepEqual(await ids(), ["r3", "r2", "r1"]);
  assert.deepEqual(await ids("?action=webhook.created"), ["r1"]);
  assert.deepEqual(await ids("?actor_id=user_root"), ["r2"]);
  assert.deepEqual(await ids("?resource_type=webhook"), ["r3", "r1"]);
  assert.deepEqual(await ids("?from=2026-01-02&to=2026-01-02"), ["r2"]);
  assert.deepEqual(await ids("?from=2026-01-02T12:00:01Z"), ["r3"]);

  const first = await read("?limit=2");
  assert.deepEqual(first.events.map((e) => e.resource_id), ["r3", "r2"]);
  assert.ok(first.next_cursor);
  const last = await read(`?limit=2&cursor=${encodeURIComponent(first.next_cursor)}`);
  assert.deepEqual([last.events.map((e) => e.resource_id), last.next_cursor], [["r1"], null]);

  const csv = await api("GET", `${path}?format=csv&limit=1`, { token });
  assert.equal(csv.headers.get("content-type"), "text/csv; charset=utf-8");
  assert.ok(csv.headers.get("x-gitfacet-next-cursor"));
  const lines = csv.text.split("\r\n");
  assert.equal(lines.length, 3);
  assert.match(lines[0], /^created_at,actor_type,actor_id,action,/);
  assert.match(lines[1], /^"2026-01-03T12:00:00\.123456Z","user","user_boss","webhook\.deleted"/);

  for (const query of ["?limit=0", "?cursor=nope", "?from=yesterday", "?format=xml", "?workspace_id=beta"]) {
    assert.equal((await api("GET", `${path}${query}`, { token })).status, 400, query);
  }
});

// ---------------------------------------------------------------------------
// Client secrets of service accounts.
// ---------------------------------------------------------------------------

test("service-account secrets: the owner creates one, shown once, lists and revokes it", async () => {
  const token = await as("owner");
  const created = await api("POST", SECRETS, { token, body: { name: "github-actions" } });
  assert.equal(created.status, 201, created.text);
  const { clientId, secret, info } = created.body;
  assert.deepEqual([clientId, info.name, info.createdBy], [`gfc_${"1".repeat(32)}`, "github-actions", "owner"]);
  assert.match(secret, /^gfcs_[A-Za-z0-9_-]{43}$/);
  assert.deepEqual(await rows("SELECT machine_id, secret_hash FROM workspace_service_account_secrets WHERE id = $1", [info.id]), [{ machine_id: "mch_ci", secret_hash: hashSecret(secret) }]);

  // A repository admin who does not own the account sees it too, known by their verified email.
  for (const who of ["owner", "root"]) {
    const listed = await api("GET", SECRETS, { token: await as(who) });
    assert.deepEqual([listed.status, listed.body], [200, { clientId, secrets: [info] }], who);
    assert.ok(!listed.text.includes(secret));
  }

  assert.equal((await api("DELETE", SECRETS, { token, body: { secretId: randomUUID() } })).status, 404);
  assert.deepEqual((await api("DELETE", SECRETS, { token, body: { secretId: info.id } })).body, { ok: true });
  assert.deepEqual((await api("GET", SECRETS, { token })).body, { clientId, secrets: [] });
});

test("service-account secrets: anyone else gets 404, workspace admins included, and changes nothing", async () => {
  const kept = (await api("POST", SECRETS, { token: await as("root"), body: { name: "kept" } })).body.info.id;
  // `other` is in the directory, `boss` is not: neither learns whether the account exists.
  for (const who of ["other", "boss"]) {
    const token = await as(who);
    for (const [method, sent] of SECRET_ROUTES) {
      const body = method === "DELETE" ? { secretId: kept } : sent;
      const real = await api(method, SECRETS, { token, body });
      const unknown = await api(method, secretsOf("agent-nobody"), { token, body });
      assert.deepEqual([real.status, real.body.error], [404, "not_found"], `${who} ${method}`);
      assert.deepEqual([unknown.status, unknown.text.replaceAll("agent-nobody", "agent-ci")], [404, real.text], `${who} ${method}`);
    }
  }
  assert.deepEqual(await rows("SELECT id FROM workspace_service_account_secrets"), [{ id: kept }]);
});

test("service-account secrets: a repository or an account bound elsewhere is missing", async () => {
  for (const who of ["owner", "root"]) {
    const token = await as(who);
    for (const path of [secretsOf("agent-stray"), secretsOf("root"), secretsOf("agent-ci", foreignRepo), secretsOf("agent-ci", randomUUID()), secretsOf("agent-ci", "brain")]) {
      for (const [method, body] of SECRET_ROUTES) assert.equal((await api(method, path, { token, body })).status, 404, `${who} ${method} ${path}`);
    }
  }
  // The right repository, named through a workspace it is not in.
  assert.equal((await api("GET", secretsOf("agent-ci", repoId, "/workspaces/beta"), { token: await as("alien") })).status, 404);
});

test("service-account secrets: bad names, the limit and an unreachable GitHub", async (t) => {
  const token = await as("owner");
  for (const body of [{}, { name: " " }, { name: "x".repeat(81) }]) {
    const res = await api("POST", SECRETS, { token, body });
    assert.deepEqual([res.status, res.body.error], [422, "invalid"], JSON.stringify(body));
  }
  for (const method of ["POST", "DELETE"]) assert.equal((await api(method, SECRETS, { token, body: [] })).status, 400);

  await pg.query("DELETE FROM workspace_service_account_secrets");
  for (let i = 0; i < MAX_SECRETS; i++) assert.equal((await api("POST", SECRETS, { token, body: { name: `s${i}` } })).status, 201);
  const full = await api("POST", SECRETS, { token, body: { name: "one more" } });
  assert.deepEqual([full.status, full.body.error], [409, "limit"]);

  githubDown = true;
  t.after(() => { githubDown = false; });
  t.mock.method(console, "error", () => {});
  for (const [method, body] of SECRET_ROUTES) assert.equal((await api(method, SECRETS, { token, body })).status, 503, method);
  assert.equal(await count("workspace_service_account_secrets"), MAX_SECRETS);
});
