// The real /api/v1 control-plane handlers, with the real Better Auth instance (lib/server/auth.ts)
// and every migration, on an in-process Postgres. Only the connection pool is replaced, and emails
// are read from the development log.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test, { after, before, beforeEach } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { decodeJwt } from "jose";

const ORIGIN = "https://app.example.test";
const RESOURCE = `${ORIGIN}/api/v1`;
const ADMIN_ORG = "org_gitfacet";
const env = {
  NODE_ENV: "test",
  APP_URL: ORIGIN,
  BETTER_AUTH_URL: ORIGIN,
  BETTER_AUTH_SECRET: "test-secret-test-secret-test-secret",
  GITFACET_ADMIN_ORG_ID: ADMIN_ORG,
};
const UNSET = ["BETTER_AUTH_API_KEY", "SMTP_PASSWORD", "GITACL_OIDC_AUDIENCE", "GITFACET_TRUST_RAILWAY_PROXY"];

const pg = new PGlite();
const run = async (input: string | { text: string; values?: unknown[] }, params?: unknown[]) => {
  const [sql, values] = typeof input === "string" ? [input, params] : [input.text, input.values];
  const result = await pg.query(sql, values);
  return { rows: result.rows, rowCount: result.rows.length || result.affectedRows || 0, command: /^\s*(\w+)/.exec(sql)?.[1].toUpperCase() };
};
const pool = { query: run, connect: async () => ({ query: run, release() {} }), end: async () => {}, on() {} };
(globalThis as { apiPool?: unknown }).apiPool = pool;

const moduleOf = (source: string) => ({ shortCircuit: true, url: `data:text/javascript,${encodeURIComponent(source)}` });
const DB = `const pool = globalThis.apiPool;
  export const getPool = () => pool; export const query = (text, params = []) => pool.query(text, params);
  export const withTransaction = async (fn) => {
    await query("BEGIN");
    try { const out = await fn(pool); await query("COMMIT"); return out; } catch (error) { await query("ROLLBACK"); throw error; }
  };
  export const pgPool = { query, withTransaction };`;
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "server-only") return moduleOf("");
    if (/^next\/(server|headers|navigation)$/.test(specifier)) return next(`${specifier}.js`, context);
    const url = specifier.startsWith("@/") ? new URL(`../${specifier.slice(2)}`, import.meta.url)
      : /^\.\.?\//.test(specifier) && context.parentURL?.startsWith("file:") ? new URL(specifier, context.parentURL) : null;
    if (!url || url.pathname.includes("/node_modules/")) return next(specifier, context);
    if (/\/lib\/server\/db(?:\.ts)?$/.test(url.pathname)) return moduleOf(DB);
    return next(/\.(ts|js|json)$/.test(url.pathname) ? url.href : `${url.href}.ts`, context);
  },
});

const saved = { env: { ...process.env }, info: console.info };
/** Last code or link emailed, by address. */
const emails = new Map<string, string>();
let server: typeof import("./server/auth.ts");

type Answer = { status: number; headers: Headers; body: Record<string, any> }; // eslint-disable-line @typescript-eslint/no-explicit-any
type Options = { token?: string; body?: unknown; headers?: Record<string, string> };

const answer = async (res: Response): Promise<Answer> => ({ status: res.status, headers: res.headers, body: await res.json().catch(() => ({})) });

/** Calls the handler Next.js would route `path` to. */
async function api(method: string, path: string, { token, body, headers }: Options = {}): Promise<Answer> {
  const url = new URL(`/api/v1${path}`, ORIGIN);
  const params: Record<string, string> = {};
  const file = path.split("?")[0].replace(/^\/(invitations|admin\/enrollments|workspaces)\/(?!handle-available)([^/]+)/, (_, base: string, id: string) => {
    const name = base === "workspaces" ? "workspace" : "id";
    params[name] = id;
    return `/${base}/[${name}]`;
  });
  const route = (await import(new URL(`../app/api/v1${file}/route.ts`, import.meta.url).href)) as Record<string, (req: Request, ctx: unknown) => Promise<Response>>;
  const req = new Request(url, {
    method,
    headers: { ...(token ? { Authorization: `Bearer ${token}` } : {}), ...(body === undefined ? {} : { "Content-Type": "application/json" }), ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return answer(await route[method](req, { params: Promise.resolve(params) }));
}

/** Calls Better Auth like a browser or gfct would. */
const authCall = (path: string, body: unknown, headers: Record<string, string> = {}) =>
  server.auth().handler(
    new Request(`${ORIGIN}/api/auth${path}`, {
      method: "POST",
      headers: { "Content-Type": body instanceof URLSearchParams ? "application/x-www-form-urlencoded" : "application/json", origin: ORIGIN, ...headers },
      body: body instanceof URLSearchParams ? body : JSON.stringify(body),
    }),
  );

const rows = async <T>(sql: string, params: unknown[] = []) => (await pg.query<T>(sql, params)).rows;
const count = async (from: string, params: unknown[] = []) => (await rows<{ n: number }>(`SELECT count(*)::int AS n FROM ${from}`, params))[0].n;

let serial = 0;
const unique = (name: string) => `${name}${++serial}`;

async function addUser(name: string, verified = true) {
  const id = `user_${name}`, email = `${name}@example.com`;
  await pg.query(`INSERT INTO "user" (id, name, email, "emailVerified", "createdAt", "updatedAt") VALUES ($1, $2, $3, $4, now(), now())`, [id, name, email, verified]);
  return { id, email, name };
}
async function addWorkspace(slug: string, id = `org_${slug}`) {
  await pg.query(`INSERT INTO "organization" (id, name, slug, "createdAt") VALUES ($1, $2, $3, now())`, [id, `${slug} Inc`, slug]);
  await pg.query("INSERT INTO workspaces (org_id, slug, name) VALUES ($1, $2, $3)", [id, slug, `${slug} Inc`]);
  return id;
}
const addMember = (userId: string, orgId: string, role: string) =>
  pg.query(`INSERT INTO "member" (id, "organizationId", "userId", role, "createdAt") VALUES ($1, $2, $3, $4, now())`, [unique("mem"), orgId, userId, role]);
async function addInvitation(email: string, orgId: string, { role = "member", status = "pending", expires = "1 day" } = {}) {
  const id = unique("inv");
  await pg.query(
    `INSERT INTO "invitation" (id, "organizationId", email, role, status, "expiresAt", "createdAt", "inviterId") VALUES ($1, $2, $3, $4, $5, now() + $6::interval, now(), 'user_admin')`,
    [id, orgId, email, role, status, expires],
  );
  return id;
}
const sign = async (payload: Record<string, unknown>) => {
  const iat = Math.floor(Date.now() / 1000);
  const claims = { iss: `${ORIGIN}/api/auth`, aud: RESOURCE, iat, exp: iat + 600, scope: "api", ...payload };
  return (await server.auth().api.signJWT({ body: { payload: claims } })).token;
};
const tokenFor = (userId: string, scope = "api") => sign({ sub: userId, scope });

/** The whole email-code exchange, like gfct. */
async function signInByCode(email: string, extra: { mode?: string; name?: string } = {}) {
  const start = await api("POST", "/auth/otp/start", { body: { email, ...extra } });
  assert.equal(start.status, 200, JSON.stringify(start.body));
  return api("POST", "/auth/otp/verify", { body: { email, code: emails.get(email), name: extra.name } });
}

before(async () => {
  for (const key of UNSET) delete process.env[key];
  Object.assign(process.env, env);
  const migrations = new URL("../db/migrations/", import.meta.url);
  for (const name of readdirSync(migrations).filter((f) => f.endsWith(".sql")).sort()) await pg.exec(readFileSync(new URL(name, migrations), "utf8"));
  console.info = (line: string) => {
    const [, to, content] = /^\[dev email\] .+ to (\S+): (.+)$/.exec(line) ?? [];
    if (to) emails.set(to, content);
  };
  server = await import("./server/auth.ts");
  await addUser("admin");
  await addWorkspace("gitfacet", ADMIN_ORG);
  await addMember("user_admin", ADMIN_ORG, "owner");
});
after(async () => {
  hooks.deregister();
  console.info = saved.info;
  for (const key of [...Object.keys(env), ...UNSET]) if (saved.env[key] === undefined) delete process.env[key]; else process.env[key] = saved.env[key];
  await pg.close();
});
beforeEach(async () => {
  await pg.exec("DELETE FROM web_rate_limits");
});

const EVERY_ROUTE: [method: string, path: string][] = [
  ["GET", "/auth/me"],
  ["GET", "/admin/enrollments"], ["POST", "/admin/enrollments"], ["DELETE", "/admin/enrollments/x"], ["POST", "/admin/enrollments/x/resend"], ["GET", "/admin/workspaces"],
  ["GET", "/workspaces"], ["POST", "/workspaces"], ["PATCH", "/workspaces/acme"], ["GET", "/workspaces/handle-available?slug=acme"], ["PATCH", "/workspaces/handle-available"],
  ["GET", "/invitations"], ["POST", "/invitations/x/accept"], ["POST", "/invitations/x/reject"],
];

test("every route refuses a request that only carries a session cookie", async () => {
  await authCall("/email-otp/send-verification-otp", { email: "admin@example.com", type: "sign-in" });
  const signedIn = await authCall("/sign-in/email-otp", { email: "admin@example.com", otp: emails.get("admin@example.com") });
  const cookie = signedIn.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
  assert.ok(await server.auth().api.getSession({ headers: new Headers({ cookie }) }), "the cookie is a live admin session");
  for (const [method, path] of EVERY_ROUTE) {
    const res = await api(method, path, { headers: { cookie, origin: ORIGIN }, ...(method === "GET" ? {} : { body: {} }) });
    assert.equal(res.status, 401, `${method} ${path}`);
    assert.equal(res.headers.get("www-authenticate"), "Bearer");
    assert.match(res.headers.get("cache-control") ?? "", /no-store/);
    assert.equal(res.headers.get("vary"), "Authorization");
  }
});

test("only a token of ours made for this API is accepted", async () => {
  const { id, email } = await addUser(unique("ada"));
  const refused: Record<string, string> = {
    "Git gateway ID token": await sign({ sub: id, aud: "gfct", email, email_verified: true }),
    "MCP token": await sign({ sub: id, aud: `${ORIGIN}/gitfacet/mcp`, client_id: "gfct" }),
    "token without audience": await sign({ sub: id, aud: undefined }),
    "another issuer": await sign({ sub: id, iss: "https://other.example.test/api/auth" }),
    "expired token": await sign({ sub: id, exp: Math.floor(Date.now() / 1000) - 60 }),
    "another OAuth client": await sign({ sub: id, client_id: "self-registered", azp: "self-registered", scope: "openid email" }),
    "mixed OAuth client": await sign({ sub: id, client_id: "gfct", azp: "self-registered" }),
    "unknown scope": await sign({ sub: id, scope: "openid" }),
    "service account": await sign({ sub: `mch_${"a".repeat(32)}` }),
    "unknown user": await sign({ sub: "user_nobody" }),
    "unverified user": await tokenFor((await addUser(unique("eve"), false)).id),
  };
  for (const [label, token] of Object.entries(refused)) assert.equal((await api("GET", "/auth/me", { token })).status, 401, label);

  const token = await tokenFor(id);
  const [head, , signature] = token.split(".");
  const forged = Buffer.from(JSON.stringify({ ...decodeJwt(token), sub: "user_admin" })).toString("base64url");
  assert.equal((await api("GET", "/auth/me", { token: `${head}.${forged}.${signature}` })).status, 401);
  assert.equal((await api("GET", "/auth/me", { token })).status, 200);

  await pg.query(`UPDATE "user" SET "emailVerified" = false WHERE id = $1`, [id]);
  assert.equal((await api("GET", "/auth/me", { token })).status, 401, "the user is read again on every call");
});

test("GitFacet admin routes answer 404 to anyone else and 403 to an onboarding token", async () => {
  const { id } = await addUser(unique("bob"));
  await addMember(id, await addWorkspace(unique("bobs")), "owner");
  await addMember(id, ADMIN_ORG, "member");
  for (const [method, path] of EVERY_ROUTE.filter(([, p]) => p.startsWith("/admin/"))) {
    const body = method === "GET" ? undefined : { email: "x@example.com" };
    assert.equal((await api(method, path, { token: await tokenFor(id), body })).status, 404, `${method} ${path}`);
    const onboarding = await api(method, path, { token: await tokenFor("user_admin", "onboarding"), body });
    assert.deepEqual([onboarding.status, onboarding.body.error], [403, "insufficient_scope"], `${method} ${path}`);
  }
  assert.equal(await count("workspace_enrollments WHERE email = 'x@example.com'"), 0);
});

test("an onboarding token reaches the workspace and invitation routes, not workspace administration", async () => {
  const { id } = await addUser(unique("cleo"));
  const org = await addWorkspace(unique("cleos"));
  await addMember(id, org, "owner");
  const token = await tokenFor(id, "onboarding");
  for (const path of ["/auth/me", "/workspaces", "/invitations"]) assert.equal((await api("GET", path, { token })).status, 200, path);
  assert.equal((await api("POST", "/invitations/unknown/accept", { token })).status, 404);
  assert.equal((await api("POST", "/invitations/unknown/reject", { token })).status, 404);
  // Past the scope check: refused for lack of an enrollment.
  assert.equal((await api("POST", "/workspaces", { token, body: { name: "Second", slug: unique("second") } })).body.error, "invite_only");
  for (const slug of [org.slice(4), "handle-available"]) {
    const res = await api("PATCH", `/workspaces/${slug}`, { token, body: { name: "Renamed" } });
    assert.deepEqual([res.status, res.body.error], [403, "insufficient_scope"]);
  }
});

test("a code is only sent to an account, an invitation or an enrollment", async () => {
  for (const mode of ["signup", "signin"]) {
    const res = await api("POST", "/auth/otp/start", { body: { email: "stranger@example.com", mode } });
    assert.deepEqual([res.status, res.body.error], [403, "invite_only"]);
  }
  // An account made for an invitation that was then withdrawn proves nothing about the email.
  const { email } = await addUser(unique("reserved"), false);
  assert.equal((await api("POST", "/auth/otp/start", { body: { email } })).status, 403);
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email, code: "123456" } })).status, 403);
  assert.equal(emails.has("stranger@example.com") || emails.has(email), false);

  await addInvitation(email, ADMIN_ORG);
  const signin = await api("POST", "/auth/otp/start", { body: { email, mode: "signin" } });
  assert.deepEqual([signin.status, signin.body.error], [404, "no_account"]);
  assert.equal((await api("POST", "/auth/otp/start", { body: { email, mode: "signup" } })).status, 200);

  for (const body of [{}, { email: "nope" }, { email, mode: "other" }, { email, name: " " }]) {
    assert.equal((await api("POST", "/auth/otp/start", { body })).status, 400, JSON.stringify(body));
  }
});

test("a wrong code is refused, and a code works once", async () => {
  const { email } = await addUser(unique("dan"));
  await api("POST", "/auth/otp/start", { body: { email } });
  const code = emails.get(email)!;
  const wrong = await api("POST", "/auth/otp/verify", { body: { email, code: code === "000000" ? "000001" : "000000" } });
  assert.deepEqual([wrong.status, wrong.body.error], [400, "invalid_code"]);
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email, code: "12345" } })).status, 400);
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email, code } })).status, 200);
  assert.equal((await api("POST", "/auth/otp/verify", { body: { email, code } })).status, 400);
});

test("codes are rate limited per email", async () => {
  const { email } = await addUser(unique("dora"));
  let last: Answer | undefined;
  for (let i = 0; i < 11; i++) last = await api("POST", "/auth/otp/start", { body: { email } });
  assert.equal(last?.status, 429);
  assert.ok(Number(last?.headers.get("retry-after")) > 0);
});

test("signing in by code gives a one-hour token for this API and no browser session", async () => {
  const { id, email } = await addUser(unique("finn"));
  await addMember(id, ADMIN_ORG, "member");
  const res = await signInByCode(email);
  assert.equal(res.status, 200);
  assert.equal(res.headers.get("set-cookie"), null);
  assert.equal(await count(`"session" WHERE "userId" = $1`, [id]), 0);
  const claims = decodeJwt(res.body.access_token);
  assert.deepEqual(
    { ...res.body, access_token: "" },
    {
      access_token: "",
      token_type: "Bearer",
      expires_in: 3600,
      expires_at: new Date(claims.exp! * 1000).toISOString(),
      scope: "api",
      user: { id, email, name: email.split("@")[0] },
    },
  );
  assert.deepEqual([claims.iss, claims.aud, claims.sub, claims.scope, claims.exp! - claims.iat!], [`${ORIGIN}/api/auth`, RESOURCE, id, "api", 3600]);
});

test("enrollment, sign-up, workspace: from the admin's command to a working workspace without a browser", async () => {
  const admin = await tokenFor("user_admin");
  const email = `${unique("client")}@example.com`;
  const enrolled = await api("POST", "/admin/enrollments", { token: admin, body: { email: email.toUpperCase(), note: "First client" } });
  assert.equal(enrolled.status, 201);
  const { id } = enrolled.body.enrollment;
  assert.deepEqual(
    [enrolled.body.enrollment.email, enrolled.body.enrollment.status, enrolled.body.enrollment.invited_by, enrolled.body.link, enrolled.body.emailed],
    [email, "pending", "admin@example.com", `${ORIGIN}/enroll/${id}`, true],
  );
  assert.equal(emails.get(email), enrolled.body.link);

  const signedUp = await signInByCode(email, { mode: "signup", name: "Grace Hopper" });
  assert.equal(signedUp.status, 200);
  assert.deepEqual([signedUp.body.scope, signedUp.body.user.name], ["onboarding", "Grace Hopper"]);
  assert.match(signedUp.body.user.id, /^user_/);
  const token = signedUp.body.access_token;
  const me = await api("GET", "/auth/me", { token });
  assert.deepEqual(me.body, { user: signedUp.body.user, scope: "onboarding", is_platform_admin: false, workspaces: [], pending_enrollment: true, pending_invitations: [] });

  const slug = unique("hopper");
  const available = async (s: string) => (await api("GET", `/workspaces/handle-available?slug=${s}`, { token })).body;
  assert.deepEqual([await available(slug), await available("gitfacet"), await available("admin")], [{ available: true }, { available: false, reason: "taken" }, { available: false, reason: "reserved" }]);

  // A refused creation keeps the enrollment.
  assert.deepEqual((await api("POST", "/workspaces", { token, body: { name: "Hopper", slug: "admin" } })).body.error, "invalid_slug");
  const taken = await api("POST", "/workspaces", { token, body: { name: "Hopper", slug: "gitfacet" } });
  assert.deepEqual([taken.status, taken.body.error], [409, "slug_taken"]);
  assert.equal((await api("POST", "/workspaces", { token, body: { name: "", slug } })).body.error, "invalid_name");

  const created = await api("POST", "/workspaces", { token, body: { name: "Hopper", slug } });
  assert.equal(created.status, 201, JSON.stringify(created.body));
  const orgId = created.body.workspace.id;
  assert.deepEqual(created.body.workspace, { id: orgId, slug, name: "Hopper", role: "org:admin", owner: true });
  assert.deepEqual(await rows(`SELECT "userId", role FROM "member" WHERE "organizationId" = $1`, [orgId]), [{ userId: signedUp.body.user.id, role: "owner" }]);
  assert.deepEqual(await rows("SELECT organization_id, used_at IS NOT NULL AS used FROM workspace_enrollments WHERE id = $1", [id]), [{ organization_id: orgId, used: true }]);

  const second = await api("POST", "/workspaces", { token, body: { name: "Second", slug: unique("hopper") } });
  assert.deepEqual([second.status, second.body.error], [403, "invite_only"]);
  assert.equal((await api("GET", `/workspaces/handle-available?slug=x1`, { token })).status, 403);
  assert.deepEqual((await api("GET", "/workspaces", { token })).body.workspaces, [created.body.workspace]);

  assert.equal((await signInByCode(email)).body.scope, "api", "the next sign-in has full access");
  assert.equal((await api("DELETE", `/admin/enrollments/${id}`, { token: admin })).status, 409);
  assert.equal((await api("POST", `/admin/enrollments/${id}/resend`, { token: admin })).status, 409);
  const listed = (await api("GET", "/admin/workspaces", { token: admin })).body.workspaces.find((w: { id: string }) => w.id === orgId);
  assert.deepEqual([listed.slug, listed.members, listed.owners], [slug, 1, [email]]);
});

test("an invited person signs up and joins without a browser, taking over the account made for them", async () => {
  const { id, email } = await addUser(unique("pia"), false);
  await pg.query(`UPDATE "user" SET name = '' WHERE id = $1`, [id]);
  const slug = unique("initech");
  const invitation = await addInvitation(email, await addWorkspace(slug));
  const signedUp = await signInByCode(email, { mode: "signup", name: "Pia" });
  assert.deepEqual([signedUp.status, signedUp.body.scope, signedUp.body.user], [200, "onboarding", { id, email, name: "Pia" }]);
  const token = signedUp.body.access_token;
  assert.deepEqual((await api("GET", "/auth/me", { token })).body.pending_invitations.map((i: { id: string }) => i.id), [invitation]);
  assert.equal((await api("POST", `/invitations/${invitation}/accept`, { token })).status, 200);
  assert.equal((await api("GET", "/workspaces", { token })).body.workspaces[0].slug, slug);
  assert.equal((await signInByCode(email)).body.scope, "api");
});

test("a first workspace, created or joined, gives full access without a new sign-in", async () => {
  const enroll = (email: string) =>
    pg.query("INSERT INTO workspace_enrollments (id, email, note, invited_by, expires_at) VALUES ($1, $2, '', 'admin@example.com', now() + interval '1 day')", [unique("enr"), email]);
  const [founder, guest] = [await addUser(unique("rosa")), await addUser(unique("saul"))];
  await enroll(founder.email);
  const create = (token: string) => {
    const slug = unique("first");
    return api("POST", "/workspaces", { token, body: { name: "First", slug } });
  };
  const accept = async (token: string, email: string) => {
    const invitation = await addInvitation(email, await addWorkspace(unique("joined")), { role: "admin" });
    return api("POST", `/invitations/${invitation}/accept`, { token });
  };

  const tokens = [await tokenFor(founder.id, "onboarding"), await tokenFor(guest.id, "onboarding")];
  const answers = [await create(tokens[0]), await accept(tokens[1], guest.email)];
  assert.deepEqual(answers.map((a) => a.status), [201, 200]);
  for (const [i, { body, headers }] of answers.entries()) {
    const claims = decodeJwt(body.auth.access_token);
    assert.deepEqual(
      { ...body.auth, access_token: "" },
      { access_token: "", token_type: "Bearer", expires_in: 3600, expires_at: new Date(claims.exp! * 1000).toISOString(), scope: "api" },
    );
    assert.deepEqual([claims.sub, claims.aud, claims.scope], [[founder, guest][i].id, RESOURCE, "api"]);
    assert.equal(headers.get("cache-control"), "no-store");
    const rename = (token: string) => api("PATCH", `/workspaces/${body.workspace.slug}`, { token, body: { name: "Renamed" } });
    assert.equal((await rename(tokens[i])).status, 403, "the first token stays limited");
    assert.equal((await rename(body.auth.access_token)).status, 200);
  }

  // Someone with full access already gets no second token; nor does anyone from a refused call.
  await enroll(founder.email);
  for (const [answer, status] of [[await create(answers[0].body.auth.access_token), 201], [await accept(answers[1].body.auth.access_token, guest.email), 200], [await create(tokens[1]), 403]] as const) {
    assert.deepEqual([answer.status, "auth" in answer.body], [status, false]);
  }
});

test("a creation that loses the race for a handle gives the enrollment back", async () => {
  const { id, email } = await addUser(unique("gil"));
  await pg.query("INSERT INTO workspace_enrollments (id, email, note, invited_by, expires_at) VALUES ($1, $2, '', 'admin@example.com', now() + interval '1 day')", [unique("enr"), email]);
  const slug = unique("race");
  // The other person's organization lands right after the enrollment is claimed.
  await pg.exec(`CREATE FUNCTION rival() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
      INSERT INTO "organization" (id, name, slug, "createdAt") VALUES ('org_rival', 'Rival', '${slug}', now()); RETURN NEW; END $$;
    CREATE TRIGGER rival AFTER UPDATE ON workspace_enrollments FOR EACH ROW WHEN (NEW.used_at IS NOT NULL) EXECUTE FUNCTION rival()`);
  try {
    const res = await api("POST", "/workspaces", { token: await tokenFor(id, "onboarding"), body: { name: "Race", slug } });
    assert.deepEqual([res.status, res.body.error], [409, "slug_taken"]);
  } finally {
    await pg.exec("DROP TRIGGER rival ON workspace_enrollments; DROP FUNCTION rival");
  }
  assert.equal(await count("workspace_enrollments WHERE email = $1 AND used_at IS NULL", [email]), 1);
});

test("enrollments: silent creation, resend, revoke", async () => {
  const token = await tokenFor("user_admin");
  const email = `${unique("quiet")}@example.com`;
  const created = await api("POST", "/admin/enrollments", { token, body: { email, notify: false } });
  assert.deepEqual([created.status, created.body.emailed, emails.has(email)], [201, false, false]);
  const { id } = created.body.enrollment;
  const resent = await api("POST", `/admin/enrollments/${id}/resend`, { token });
  assert.deepEqual([resent.status, resent.body.emailed, emails.get(email)], [200, true, created.body.link]);
  assert.equal((await api("DELETE", `/admin/enrollments/${id}`, { token })).status, 200);
  assert.equal((await api("DELETE", `/admin/enrollments/${id}`, { token })).status, 409);
  assert.equal((await api("DELETE", "/admin/enrollments/unknown", { token })).status, 404);
  assert.equal((await api("POST", "/admin/enrollments/unknown/resend", { token })).status, 404);
  const listed = (await api("GET", "/admin/enrollments", { token })).body.enrollments.find((e: { id: string }) => e.id === id);
  assert.equal(listed.status, "revoked");
  for (const body of [{}, { email: "nope" }, { email, notify: "yes" }]) assert.equal((await api("POST", "/admin/enrollments", { token, body })).status, 400);
});

test("only a workspace's admins change it, and the change is logged", async () => {
  const slug = unique("acme");
  const org = await addWorkspace(slug);
  const [boss, member, outsider] = [await addUser(unique("hana")), await addUser(unique("ivan")), await addUser(unique("jude"))];
  await addMember(boss.id, org, "admin");
  await addMember(member.id, org, "member");
  const patch = async (userId: string, path: string, body: unknown) => api("PATCH", `/workspaces/${path}`, { token: await tokenFor(userId), body });

  assert.equal((await patch(outsider.id, slug, { name: "Mine" })).status, 404);
  assert.equal((await patch(outsider.id, "no-such-workspace", { name: "Mine" })).status, 404);
  assert.deepEqual((await patch(member.id, slug, { name: "Mine" })).body, { error: "not_admin" });
  assert.equal((await patch(boss.id, slug, { slug: "gitfacet" })).status, 409);
  assert.equal((await patch(boss.id, slug, { slug: "admin" })).status, 400);
  assert.equal(await count("workspace_audit_events e JOIN workspaces w ON w.id = e.workspace_id WHERE w.org_id = $1", [org]), 0);

  const next = unique("acme");
  const updated = await patch(boss.id, slug, { name: "Acme Corp", slug: next });
  assert.deepEqual([updated.status, updated.body.workspace], [200, { id: org, slug: next, name: "Acme Corp", role: "org:admin", owner: false }]);
  assert.deepEqual(await rows(`SELECT name FROM "organization" WHERE id = $1`, [org]), [{ name: "Acme Corp" }]);
  assert.deepEqual(await rows("SELECT e.actor_id, e.action, e.metadata FROM workspace_audit_events e JOIN workspaces w ON w.id = e.workspace_id WHERE w.org_id = $1", [org]), [
    { actor_id: boss.id, action: "workspace.updated", metadata: { name: { from: `${slug} Inc`, to: "Acme Corp" }, slug: { from: slug, to: next } } },
  ]);

  await pg.query(`DELETE FROM "member" WHERE "userId" = $1`, [boss.id]);
  assert.equal((await patch(boss.id, next, { name: "Again" })).status, 404, "the role is read again on every call");
});

test("a workspace called handle-available can be changed too", async () => {
  const { id } = await addUser(unique("kim"));
  await addMember(id, await addWorkspace("handle-available", "org_handles"), "owner");
  const res = await api("PATCH", "/workspaces/handle-available", { token: await tokenFor(id), body: { name: "Handles" } });
  assert.deepEqual([res.status, res.body.workspace.name], [200, "Handles"]);
});

test("an invitation is listed, accepted and rejected only by the person it was sent to", async () => {
  const slug = unique("globex");
  const org = await addWorkspace(slug);
  const [guest, other] = [await addUser(unique("lena")), await addUser(unique("mona"))];
  const id = await addInvitation(guest.email.toUpperCase(), org, { role: "admin" });
  const [token, otherToken] = [await tokenFor(guest.id, "onboarding"), await tokenFor(other.id, "onboarding")];

  assert.deepEqual((await api("GET", "/invitations", { token: otherToken })).body, { invitations: [] });
  for (const verb of ["accept", "reject"]) assert.equal((await api("POST", `/invitations/${id}/${verb}`, { token: otherToken })).status, 404);
  const [listed] = (await api("GET", "/invitations", { token })).body.invitations;
  assert.deepEqual({ ...listed, expires_at: "" }, { id, organization_id: org, workspace_slug: slug, workspace_name: `${slug} Inc`, role: "org:admin", expires_at: "" });

  const accepted = await api("POST", `/invitations/${id}/accept`, { token });
  const { auth: _auth, ...body } = accepted.body;
  assert.deepEqual([accepted.status, body], [200, { workspace: { id: org, slug, name: `${slug} Inc`, role: "org:admin", owner: false }, joined: true }]);
  assert.deepEqual(await rows(`SELECT status FROM "invitation" WHERE id = $1`, [id]), [{ status: "accepted" }]);
  assert.deepEqual(await rows("SELECT e.actor_id, e.action, e.resource_id, e.metadata FROM workspace_audit_events e JOIN workspaces w ON w.id = e.workspace_id WHERE w.org_id = $1", [org]), [
    { actor_id: guest.id, action: "member.joined", resource_id: guest.id, metadata: { role: "admin" } },
  ]);
  assert.equal((await api("POST", `/invitations/${id}/accept`, { token })).status, 404, "an invitation works once");

  // Invited again while a member: no second membership, and the role stays.
  const again = await addInvitation(guest.email, org, { role: "member" });
  assert.equal((await api("POST", `/invitations/${again}/accept`, { token })).body.joined, false);
  assert.deepEqual(await rows(`SELECT role FROM "member" WHERE "organizationId" = $1`, [org]), [{ role: "admin" }]);
  assert.equal(await count("workspace_audit_events e JOIN workspaces w ON w.id = e.workspace_id WHERE w.org_id = $1", [org]), 1);

  const rejected = await addInvitation(other.email, org);
  assert.equal((await api("POST", `/invitations/${rejected}/reject`, { token: otherToken })).status, 200);
  assert.deepEqual(await rows(`SELECT status FROM "invitation" WHERE id = $1`, [rejected]), [{ status: "rejected" }]);
  for (const invitation of [rejected, await addInvitation(other.email, org, { expires: "-1 day" }), await addInvitation(other.email, org, { status: "canceled" })]) {
    for (const verb of ["accept", "reject"]) assert.equal((await api("POST", `/invitations/${invitation}/${verb}`, { token: otherToken })).status, 404);
  }
  assert.equal(await count(`"member" WHERE "organizationId" = $1`, [org]), 1);
});

test("a workspace at Better Auth's member limit takes nobody else", async () => {
  const org = await addWorkspace(unique("full"));
  for (let i = 0; i < 100; i++) await addMember((await addUser(unique("crowd"))).id, org, "member");
  const guest = await addUser(unique("late"));
  const id = await addInvitation(guest.email, org);
  const res = await api("POST", `/invitations/${id}/accept`, { token: await tokenFor(guest.id, "onboarding") });
  assert.deepEqual([res.status, res.body.error], [403, "workspace_full"]);
  assert.deepEqual(await rows(`SELECT status FROM "invitation" WHERE id = $1`, [id]), [{ status: "pending" }]);
});

/** `gfct auth login --device`, approved in a browser. Returns the tokens gfct stores. */
async function gfctLogin(email: string) {
  await authCall("/email-otp/send-verification-otp", { email, type: "sign-in" });
  const signedIn = await authCall("/sign-in/email-otp", { email, otp: emails.get(email) });
  const cookie = signedIn.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
  const device = await answer(await authCall("/device/code", new URLSearchParams({ client_id: "gfct", scope: "openid email profile offline_access" })));
  await server.auth().handler(new Request(`${ORIGIN}/api/auth/device?user_code=${device.body.user_code}`, { headers: { cookie } }));
  assert.equal((await authCall("/device/approve", { userCode: device.body.user_code }, { cookie })).status, 200);
  const tokens = await answer(await authCall("/oauth2/token", new URLSearchParams({ grant_type: "urn:ietf:params:oauth:grant-type:device_code", device_code: device.body.device_code, client_id: "gfct" })));
  assert.equal(tokens.status, 200, JSON.stringify(tokens.body));
  return tokens.body;
}
const refresh = async (fields: Record<string, string>) => answer(await authCall("/oauth2/token", new URLSearchParams({ grant_type: "refresh_token", client_id: "gfct", ...fields })));

test("gfct's refresh token gives a control-plane token, and keeps renewing the Git token", async () => {
  const { id, email } = await addUser(unique("nora"));
  await addMember(id, ADMIN_ORG, "admin");
  const login = await gfctLogin(email);
  assert.equal(decodeJwt(login.id_token).aud, "gfct");
  for (const token of [login.id_token, login.access_token]) assert.equal((await api("GET", "/auth/me", { token })).status, 401);

  const exchanged = await refresh({ refresh_token: login.refresh_token, resource: RESOURCE });
  assert.equal(exchanged.status, 200, JSON.stringify(exchanged.body));
  const claims = decodeJwt(exchanged.body.access_token);
  assert.ok([claims.aud].flat().includes(RESOURCE));
  assert.deepEqual([claims.iss, claims.sub, exchanged.body.expires_in], [`${ORIGIN}/api/auth`, id, 3600]);
  const me = await api("GET", "/auth/me", { token: exchanged.body.access_token });
  assert.deepEqual([me.status, me.body.scope, me.body.is_platform_admin], [200, "api", true]);
  assert.equal((await api("GET", "/admin/enrollments", { token: exchanged.body.access_token })).status, 200);

  // The new refresh token still serves the credential helper (no resource), then this API again.
  const git = await refresh({ refresh_token: exchanged.body.refresh_token });
  assert.deepEqual([git.status, decodeJwt(git.body.id_token).aud], [200, "gfct"]);
  assert.equal((await refresh({ refresh_token: git.body.refresh_token, resource: RESOURCE })).status, 200);
});

test("a removed member's refresh token gives nothing", async () => {
  const { id, email } = await addUser(unique("olga"));
  await addMember(id, ADMIN_ORG, "admin");
  const login = await gfctLogin(email);
  await pg.query(`DELETE FROM "member" WHERE "userId" = $1`, [id]);
  assert.notEqual((await refresh({ refresh_token: login.refresh_token, resource: RESOURCE })).status, 200);
});

test("only gfct may ask the OAuth server for this API", async () => {
  for (const fields of [
    { client_id: "self-registered", resource: RESOURCE },
    { resource: RESOURCE },
  ]) {
    const res = await answer(await authCall("/oauth2/token", new URLSearchParams({ grant_type: "refresh_token", refresh_token: "x", ...fields })));
    assert.deepEqual([res.status, res.body.error], [400, "invalid_target"]);
  }
  // A decoy in the query string does not hide the body.
  const decoy = await answer(await authCall("/oauth2/token?resource=x&client_id=gfct", new URLSearchParams({ grant_type: "refresh_token", refresh_token: "x", client_id: "self-registered", resource: RESOURCE })));
  assert.deepEqual([decoy.status, decoy.body.error], [400, "invalid_target"]);
});
