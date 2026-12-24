import type { z } from "zod";
import type { AuditEventInput } from "./audit-log.ts";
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
  /** Records a change that was made. Never throws. */
  audit(event: Pick<AuditEventInput, "action" | "resourceType" | "resourceId" | "metadata">): Promise<unknown>;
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
  // What the audit log keeps about each change: never a token, nor a key or its identifier.
  const auditPool = (action: string, id: string, metadata?: Record<string, unknown>) => deps.audit({ action, resourceType: "runner_pool", resourceId: id, metadata });
  const auditToken = (id: string, token: Row<typeof mintRegistrationToken>) =>
    auditPool("runner_pool.registration_token_issued", id, { ephemeral_only: token.ephemeral_only, expires_at: token.expires_at });
  const view = async (pool: Pool) => ({ ...pool, runners: await store.runners(pool.id) });

  if (poolId === undefined) {
    if (req.method === "GET") return { status: 200, body: { pools: await Promise.all((await store.list()).map(view)) } };
    if (req.method !== "POST") return err(405, "method_not_allowed");
    const input = await body(req, createPoolSchema);
    if (!input) return err(400, "invalid_request");
    try { deps.requireOidcKey(); } catch { return err(409, "ci_job_oidc_not_configured"); }
    const created = await store.create(input, session.userId);
    if (!created) return err(409, "name_taken");
    const { pool, token } = created;
    await auditPool("runner_pool.created", pool.id, { name: pool.name, labels: pool.labels, encryption_configured: pool.encryption_key_id !== null });
    await auditToken(pool.id, token);
    return { status: 201, body: { pool: { ...pool, runners: [] }, ...token } };
  }
  if (runnerId !== undefined) {
    if (req.method !== "DELETE") return err(405, "method_not_allowed");
    if (!await store.revoke(poolId, runnerId)) return err(404, "not_found");
    await deps.audit({ action: "runner.revoked", resourceType: "runner", resourceId: runnerId, metadata: { pool_id: poolId } });
    return { status: 200, body: { ok: true } };
  }
  if (tokens) {
    if (req.method !== "POST") return err(405, "method_not_allowed");
    const input = await body(req, createTokenSchema);
    if (!input) return err(400, "invalid_request");
    const token = await store.mintToken(poolId, input.ephemeral_only, session.userId);
    if (!token) return err(404, "not_found");
    await auditToken(poolId, token);
    return { status: 201, body: token };
  }
  if (req.method === "GET") {
    const pool = await store.get(poolId);
    return pool ? { status: 200, body: { pool: await view(pool) } } : err(404, "not_found");
  }
  if (req.method === "PATCH") {
    const patch = await body(req, updatePoolSchema);
    if (!patch) return err(400, "invalid_request");
    const pool = await store.update(poolId, patch);
    if (!pool) return err(404, "not_found");
    if (patch.labels) await auditPool("runner_pool.updated", poolId, { name: pool.name, labels: pool.labels });
    if (patch.encryption_public_key_b64) await auditPool("runner_pool.encryption_key_changed", poolId, { name: pool.name });
    return { status: 200, body: { pool: await view(pool) } };
  }
  if (req.method !== "DELETE") return err(405, "method_not_allowed");
  if (!await store.disable(poolId)) return err(404, "not_found");
  await auditPool("runner_pool.disabled", poolId);
  return { status: 200, body: { ok: true } };
}
