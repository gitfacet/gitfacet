// The real /api/v1 control-plane handlers, with the real Better Auth instance (lib/server/auth.ts)
// and every migration, on an in-process Postgres. Only the connection pool is replaced, and emails
// are read from the development log. Importing this file sets all of it up for the test file.
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";
import { after, beforeEach } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { PGlite } from "@electric-sql/pglite";

export const ORIGIN = "https://app.example.test";
export const RESOURCE = `${ORIGIN}/api/v1`;
export const ADMIN_ORG = "org_gitfacet";
const env = {
  NODE_ENV: "test",
  APP_URL: ORIGIN,
  BETTER_AUTH_URL: ORIGIN,
  BETTER_AUTH_SECRET: "test-secret-test-secret-test-secret",
  GITFACET_ADMIN_ORG_ID: ADMIN_ORG,
};
const UNSET = ["BETTER_AUTH_API_KEY", "SMTP_PASSWORD", "GITACL_OIDC_AUDIENCE", "GITFACET_TRUST_RAILWAY_PROXY"];

export const pg = new PGlite();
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
    const url = specifier.startsWith("@/") ? new URL(`../../${specifier.slice(2)}`, import.meta.url)
      : /^\.\.?\//.test(specifier) && context.parentURL?.startsWith("file:") ? new URL(specifier, context.parentURL) : null;
    if (!url || url.pathname.includes("/node_modules/")) return next(specifier, context);
    if (/\/lib\/server\/db(?:\.ts)?$/.test(url.pathname)) return moduleOf(DB);
    return next(/\.(ts|js|json)$/.test(url.pathname) ? url.href : `${url.href}.ts`, context);
  },
});

const saved = { env: { ...process.env }, info: console.info };
/** Last code or link emailed, by address. */
export const emails = new Map<string, string>();
export let server: typeof import("../server/auth.ts");

export type Answer = { status: number; headers: Headers; text: string; body: Record<string, any> }; // eslint-disable-line @typescript-eslint/no-explicit-any
type Options = { token?: string; body?: unknown; headers?: Record<string, string> };

export async function answer(res: Response): Promise<Answer> {
  const text = await res.text();
  const body = res.headers.get("content-type")?.startsWith("application/json") ? JSON.parse(text) : {};
  return { status: res.status, headers: res.headers, text, body };
}

/** The route file and the parameters Next.js would find for `path`: at each step a fixed name wins over `[param]`. */
function routeOf(path: string): { file: string; params: Record<string, string> } {
  const params: Record<string, string> = {};
  let dir = fileURLToPath(new URL("../../app/api/v1", import.meta.url));
  for (const segment of path.split("?")[0].split("/").filter(Boolean)) {
    const names = readdirSync(dir);
    const name = names.includes(segment) ? segment : names.find((n) => /^\[\w+\]$/.test(n));
    if (!name) throw new Error(`no route for ${path}`);
    if (name !== segment) params[name.slice(1, -1)] = segment;
    dir = join(dir, name);
  }
  return { file: join(dir, "route.ts"), params };
}

/** Calls the handler Next.js would route `path` to. */
export async function api(method: string, path: string, { token, body, headers }: Options = {}): Promise<Answer> {
  const { file, params } = routeOf(path);
  const route = (await import(pathToFileURL(file).href)) as Record<string, (req: Request, ctx: unknown) => Promise<Response>>;
  const req = new Request(new URL(`/api/v1${path}`, ORIGIN), {
    method,
    headers: { ...(token ? { Authorization: `Bearer ${token}` } : {}), ...(body === undefined ? {} : { "Content-Type": "application/json" }), ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return answer(await route[method](req, { params: Promise.resolve(params) }));
}

/** Calls Better Auth like a browser or gfct would. */
export const authCall = (path: string, body: unknown, headers: Record<string, string> = {}) =>
  server.auth().handler(
    new Request(`${ORIGIN}/api/auth${path}`, {
      method: "POST",
      headers: { "Content-Type": body instanceof URLSearchParams ? "application/x-www-form-urlencoded" : "application/json", origin: ORIGIN, ...headers },
      body: body instanceof URLSearchParams ? body : JSON.stringify(body),
    }),
  );

/** The cookies of a browser session, opened with an emailed code. */
export async function sessionCookie(email: string): Promise<string> {
  await authCall("/email-otp/send-verification-otp", { email, type: "sign-in" });
  const signedIn = await authCall("/sign-in/email-otp", { email, otp: emails.get(email) });
  const cookie = signedIn.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
  if (!(await server.auth().api.getSession({ headers: new Headers({ cookie }) }))) throw new Error(`no session for ${email}`);
  return cookie;
}

export const rows = async <T>(sql: string, params: unknown[] = []) => (await pg.query<T>(sql, params)).rows;
export const count = async (from: string, params: unknown[] = []) => (await rows<{ n: number }>(`SELECT count(*)::int AS n FROM ${from}`, params))[0].n;

let serial = 0;
export const unique = (name: string) => `${name}${++serial}`;

export async function addUser(name: string, verified = true) {
  const id = `user_${name}`, email = `${name}@example.com`;
  await pg.query(`INSERT INTO "user" (id, name, email, "emailVerified", "createdAt", "updatedAt") VALUES ($1, $2, $3, $4, now(), now())`, [id, name, email, verified]);
  return { id, email, name };
}
export async function addWorkspace(slug: string, id = `org_${slug}`) {
  await pg.query(`INSERT INTO "organization" (id, name, slug, "createdAt") VALUES ($1, $2, $3, now())`, [id, `${slug} Inc`, slug]);
  await pg.query("INSERT INTO workspaces (org_id, slug, name) VALUES ($1, $2, $3)", [id, slug, `${slug} Inc`]);
  return id;
}
export const addMember = (userId: string, orgId: string, role: string) =>
  pg.query(`INSERT INTO "member" (id, "organizationId", "userId", role, "createdAt") VALUES ($1, $2, $3, $4, now())`, [unique("mem"), orgId, userId, role]);
export const sign = async (payload: Record<string, unknown>) => {
  const iat = Math.floor(Date.now() / 1000);
  const claims = { iss: `${ORIGIN}/api/auth`, aud: RESOURCE, iat, exp: iat + 600, scope: "api", ...payload };
  return (await server.auth().api.signJWT({ body: { payload: claims } })).token;
};
export const tokenFor = (userId: string, scope = "api") => sign({ sub: userId, scope });

// Not in a `before` hook: those of the importing file would not wait for it.
for (const key of UNSET) delete process.env[key];
Object.assign(process.env, env);
const migrations = new URL("../../db/migrations/", import.meta.url);
for (const name of readdirSync(migrations).filter((f) => f.endsWith(".sql")).sort()) await pg.exec(readFileSync(new URL(name, migrations), "utf8"));
// The clock of PGlite counts whole milliseconds, so two audit events often share one. A tick keeps
// them in the order they happened.
await pg.exec(`CREATE SEQUENCE audit_tick;
  ALTER TABLE workspace_audit_events ALTER COLUMN created_at SET DEFAULT now() + nextval('audit_tick') * interval '1 microsecond'`);
console.info = (line: string) => {
  const [, to, content] = /^\[dev email\] .+ to (\S+): (.+)$/.exec(line) ?? [];
  if (to) emails.set(to, content);
};
server = await import("../server/auth.ts");
await addUser("admin");
await addWorkspace("gitfacet", ADMIN_ORG);
await addMember("user_admin", ADMIN_ORG, "owner");
after(async () => {
  hooks.deregister();
  console.info = saved.info;
  for (const key of [...Object.keys(env), ...UNSET]) if (saved.env[key] === undefined) delete process.env[key]; else process.env[key] = saved.env[key];
  await pg.close();
});
beforeEach(async () => {
  await pg.exec("DELETE FROM web_rate_limits");
});
