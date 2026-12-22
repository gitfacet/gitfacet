import type { z } from "zod";
import { createPoolSchema, createTokenSchema, updatePoolSchema, UUID } from "./ci-runner-pools.ts";
import { checkOrigin, isAdmin, type ApiResult, type OrgSession } from "./org.ts";
import type { createPool, listPools, listRunners, mintRegistrationToken, updatePool } from "./server/ci-runner-pools.ts";

type Row<F extends (...args: never[]) => Promise<unknown>> = NonNullable<Awaited<ReturnType<F>>>;
type Pool = Row<typeof listPools>[number];

/** Storage already bound to one workspace. */
export type PoolStore = {
  list(): Promise<Pool[]>;
  get(poolId: string): Promise<Pool | null>;
  runners(poolId: string): Promise<Row<typeof listRunners>>;
  create(input: z.infer<typeof createPoolSchema>, userId: string): Promise<{ pool: Row<typeof createPool>; token: Row<typeof mintRegistrationToken> } | null>;
  update(poolId: string, patch: z.infer<typeof updatePoolSchema>): Promise<Row<typeof updatePool> | null>;
  disable(poolId: string): Promise<boolean>;
  mintToken(poolId: string, ephemeralOnly: boolean, userId: string): Promise<Row<typeof mintRegistrationToken> | null>;
  revoke(poolId: string, runnerId: string): Promise<boolean>;
};
export type PoolSettingsDeps = {
  session: OrgSession | null;
  appUrl?: string;
  /** Null when the organization has no workspace. */
  store(orgId: string): Promise<PoolStore | null>;
  /** Throws when jobs could not receive an identity token. */
  requireOidcKey(): void;
};
export type PoolRoute = { poolId?: string; runnerId?: string; tokens?: boolean };

const err = (status: number, error: string): ApiResult => ({ status, body: { error } });

async function body<T extends z.ZodType>(req: Request, schema: T): Promise<z.infer<T> | null> {
  const json = req.headers.get("content-type")?.split(";")[0].trim().toLowerCase() === "application/json";
  return schema.safeParse(json ? await req.json().catch(() => null) : null).data ?? null;
}

export async function runnerPoolSettings(req: Request, deps: PoolSettingsDeps, route: PoolRoute = {}): Promise<ApiResult> {
  const session = deps.session;
  if (!session?.orgId || !isAdmin(session)) return err(403, "not_admin");
  if ((req.method !== "GET" || req.headers.has("origin")) && !checkOrigin(req.headers.get("origin"), deps.appUrl)) {
    return err(403, "bad_origin");
  }
  const { poolId, runnerId, tokens } = route;
  if ([poolId, runnerId].some((id) => id !== undefined && !UUID.test(id))) return err(404, "not_found");
  const store = await deps.store(session.orgId);
  if (!store) return err(404, "no_workspace");
  const view = async (pool: Pool) => ({ ...pool, runners: await store.runners(pool.id) });

  if (poolId === undefined) {
    if (req.method === "GET") return { status: 200, body: { pools: await Promise.all((await store.list()).map(view)) } };
    if (req.method !== "POST") return err(405, "method_not_allowed");
    const input = await body(req, createPoolSchema);
    if (!input) return err(400, "invalid_request");
    try { deps.requireOidcKey(); } catch { return err(409, "ci_job_oidc_not_configured"); }
    const created = await store.create(input, session.userId);
    return created ? { status: 201, body: { pool: { ...created.pool, runners: [] }, ...created.token } } : err(409, "name_taken");
  }
  if (runnerId !== undefined) {
    if (req.method !== "DELETE") return err(405, "method_not_allowed");
    return await store.revoke(poolId, runnerId) ? { status: 200, body: { ok: true } } : err(404, "not_found");
  }
  if (tokens) {
    if (req.method !== "POST") return err(405, "method_not_allowed");
    const input = await body(req, createTokenSchema);
    if (!input) return err(400, "invalid_request");
    const token = await store.mintToken(poolId, input.ephemeral_only, session.userId);
    return token ? { status: 201, body: token } : err(404, "not_found");
  }
  if (req.method === "GET") {
    const pool = await store.get(poolId);
    return pool ? { status: 200, body: { pool: await view(pool) } } : err(404, "not_found");
  }
  if (req.method === "PATCH") {
    const patch = await body(req, updatePoolSchema);
    if (!patch) return err(400, "invalid_request");
    const pool = await store.update(poolId, patch);
    return pool ? { status: 200, body: { pool: await view(pool) } } : err(404, "not_found");
  }
  if (req.method !== "DELETE") return err(405, "method_not_allowed");
  return await store.disable(poolId) ? { status: 200, body: { ok: true } } : err(404, "not_found");
}
