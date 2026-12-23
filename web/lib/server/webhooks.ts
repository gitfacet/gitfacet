import { randomUUID } from "node:crypto";
import { lookup as dnsLookup } from "node:dns/promises";
import http from "node:http";
import https from "node:https";
import {
  buildPayload,
  decryptWebhookSecret,
  encryptWebhookSecret,
  eventsForChange,
  MAX_DELIVERIES_PER_WEBHOOK,
  MAX_WEBHOOKS_PER_WORKSPACE,
  mayAnnounce,
  newWebhookSecret,
  parseWebhookUrl,
  payloadData,
  pingPayload,
  resolveDestination,
  WEBHOOK_TIMEOUT_MS,
  WebhookError,
  webhookHeaders,
  type AclSnapshot,
  type DestinationOptions,
  type EventScope,
  type RepoChange,
  type ResolvedAddress,
  type Resolver,
  type WebhookData,
  type WebhookEventName,
  type WebhookPayload,
} from "../webhooks.ts";
import type { Queryable } from "./db.ts";

// ---------------------------------------------------------------------------
// Rows. `secret_ciphertext` is only selected by the delivery query.
// ---------------------------------------------------------------------------

export type Webhook = {
  id: string;
  repo_id: string | null;
  url: string;
  as_identity: string;
  events: WebhookEventName[];
  enabled: boolean;
  has_secret: true;
  created_by: string;
  authorized_by: string;
  created_at: string;
  updated_at: string;
};
export type WebhookInput = { repo_id: string | null; url: string; as_identity: string; events: WebhookEventName[]; enabled: boolean };
/** Outcome of one attempt. The payload stays out: an admin may not be allowed to read the paths in it. */
export type WebhookDelivery = {
  id: string;
  delivery_id: string;
  event: string;
  status: "success" | "failed";
  http_status: number | null;
  error: string | null;
  attempted_at: string;
  duration_ms: number;
};
export type DeliveryTarget = { id: string; workspace_id: string; repo_id: string | null; url: string; secret_ciphertext: string; as_identity: string; authorized_by: string };

type Row = Record<string, unknown>;
const iso = (value: unknown) => new Date(value as string).toISOString();
const PUBLIC = "id, repo_id, url, as_identity, events, enabled, created_by, authorized_by, created_at, updated_at";
const TARGET = "id, workspace_id, repo_id, url, secret_ciphertext, as_identity, authorized_by";
const DELIVERY = "id, delivery_id, event, status, http_status, error, attempted_at, duration_ms";

const toWebhook = (r: Row): Webhook => ({
  id: String(r.id),
  repo_id: (r.repo_id as string | null) ?? null,
  url: String(r.url),
  as_identity: String(r.as_identity),
  events: r.events as WebhookEventName[],
  enabled: Boolean(r.enabled),
  has_secret: true,
  created_by: String(r.created_by),
  authorized_by: String(r.authorized_by),
  created_at: iso(r.created_at),
  updated_at: iso(r.updated_at),
});
const toDelivery = (r: Row): WebhookDelivery => ({
  id: String(r.id),
  delivery_id: String(r.delivery_id),
  event: String(r.event),
  status: r.status as WebhookDelivery["status"],
  http_status: (r.http_status as number | null) ?? null,
  error: (r.error as string | null) ?? null,
  attempted_at: iso(r.attempted_at),
  duration_ms: Number(r.duration_ms),
});

export async function listWebhooks(db: Queryable, workspaceId: string): Promise<Webhook[]> {
  const { rows } = await db.query<Row>(`SELECT ${PUBLIC} FROM workspace_webhooks WHERE workspace_id=$1 ORDER BY created_at, id`, [workspaceId]);
  return rows.map(toWebhook);
}

export async function getWebhook(db: Queryable, workspaceId: string, id: string): Promise<Webhook | null> {
  const { rows } = await db.query<Row>(`SELECT ${PUBLIC} FROM workspace_webhooks WHERE workspace_id=$1 AND id=$2`, [workspaceId, id]);
  return rows[0] ? toWebhook(rows[0]) : null;
}

/** Returns the signing secret in clear: the only time it exists outside the envelope. `null`: workspace full. */
export async function createWebhook(db: Queryable, key: Buffer, workspaceId: string, userId: string, input: WebhookInput): Promise<{ webhook: Webhook; secret: string } | null> {
  const id = randomUUID();
  const secret = newWebhookSecret();
  const { rows } = await db.query<Row>(
    `INSERT INTO workspace_webhooks (id, workspace_id, repo_id, url, secret_ciphertext, as_identity, events, enabled, created_by, authorized_by)
     SELECT $1::uuid,$2::uuid,$3::uuid,$4::text,$5::text,$6::text,$7::jsonb,$8::boolean,$9::text,$9::text
      WHERE (SELECT count(*) FROM workspace_webhooks WHERE workspace_id=$2::uuid) < ${MAX_WEBHOOKS_PER_WORKSPACE}
     RETURNING ${PUBLIC}`,
    [id, workspaceId, input.repo_id, input.url, encryptWebhookSecret(key, id, secret), input.as_identity, JSON.stringify(input.events), input.enabled, userId],
  );
  return rows[0] ? { webhook: toWebhook(rows[0]), secret } : null;
}

/** Any change makes the caller the person whose read rights bound the deliveries. */
export async function updateWebhook(db: Queryable, workspaceId: string, id: string, userId: string, patch: Partial<WebhookInput>): Promise<Webhook | null> {
  const { rows } = await db.query<Row>(
    `UPDATE workspace_webhooks SET
       url=COALESCE($3::text,url), as_identity=COALESCE($4::text,as_identity), events=COALESCE($5::jsonb,events), enabled=COALESCE($6::boolean,enabled),
       repo_id=CASE WHEN $7::boolean THEN $8::uuid ELSE repo_id END, authorized_by=$9::text, updated_at=now()
     WHERE workspace_id=$1 AND id=$2 RETURNING ${PUBLIC}`,
    [workspaceId, id, patch.url ?? null, patch.as_identity ?? null, patch.events ? JSON.stringify(patch.events) : null, patch.enabled ?? null, patch.repo_id !== undefined, patch.repo_id ?? null, userId],
  );
  return rows[0] ? toWebhook(rows[0]) : null;
}

export async function deleteWebhook(db: Queryable, workspaceId: string, id: string): Promise<boolean> {
  const { rows } = await db.query("DELETE FROM workspace_webhooks WHERE workspace_id=$1 AND id=$2 RETURNING id", [workspaceId, id]);
  return rows.length > 0;
}

export async function listDeliveries(db: Queryable, workspaceId: string, webhookId: string): Promise<WebhookDelivery[]> {
  const { rows } = await db.query<Row>(
    `SELECT ${DELIVERY} FROM webhook_deliveries WHERE workspace_id=$1 AND webhook_id=$2 ORDER BY attempted_at DESC, id DESC LIMIT ${MAX_DELIVERIES_PER_WEBHOOK}`,
    [workspaceId, webhookId],
  );
  return rows.map(toDelivery);
}

async function deliveryTarget(db: Queryable, workspaceId: string, id: string): Promise<DeliveryTarget | null> {
  const { rows } = await db.query<DeliveryTarget>(`SELECT ${TARGET} FROM workspace_webhooks WHERE workspace_id=$1 AND id=$2`, [workspaceId, id]);
  return rows[0] ?? null;
}

// ---------------------------------------------------------------------------
// Delivery.
// ---------------------------------------------------------------------------

export type DeliveryOptions = DestinationOptions & { resolver?: Resolver; timeoutMs?: number };

const resolver: Resolver = (host) => dnsLookup(host, { all: true });

/**
 * POSTs to the address that was checked. The host name is only used for TLS and the Host header,
 * so a second DNS answer cannot redirect the connection. Redirects are never followed and the
 * response body is never read.
 */
function post(url: URL, address: ResolvedAddress, headers: Record<string, string>, body: string, signal: AbortSignal): Promise<number> {
  return new Promise((done, reject) => {
    const request = (url.protocol === "https:" ? https : http).request(url, {
      method: "POST",
      headers: { ...headers, "Content-Length": String(Buffer.byteLength(body)) },
      // No pooled socket: one could have been opened to an address checked earlier.
      agent: false,
      signal,
      lookup: (_host, options, callback) => {
        if (options.all) callback(null, [address]);
        else callback(null, address.address, address.family);
      },
    }, (response) => {
      done(response.statusCode ?? 0);
      response.destroy();
    });
    request.on("error", reject);
    request.end(body);
  });
}

async function attempt(key: () => Buffer, target: DeliveryTarget, deliveryId: string, payload: WebhookPayload, options: DeliveryOptions) {
  const started = Date.now();
  const signal = AbortSignal.timeout(options.timeoutMs ?? WEBHOOK_TIMEOUT_MS);
  let httpStatus: number | null = null;
  let error: string | null = null;
  try {
    const secret = decryptWebhookSecret(key(), target.id, target.secret_ciphertext);
    const url = parseWebhookUrl(target.url, options);
    const expired = new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new WebhookError("timeout")), { once: true }));
    const address = await Promise.race([resolveDestination(url, options.resolver ?? resolver, options), expired]);
    const body = JSON.stringify(payload);
    const headers = webhookHeaders({ secret, event: payload.event, deliveryId, timestamp: Math.floor(Date.now() / 1000), body });
    httpStatus = await Promise.race([post(url, address, headers, body, signal), expired]);
    if (httpStatus >= 300 && httpStatus < 400) throw new WebhookError("redirect_refused");
    if (httpStatus < 200 || httpStatus >= 300) throw new WebhookError("http_error");
  } catch (e) {
    error = e instanceof WebhookError ? e.code : signal.aborted ? "timeout" : "connection_failed";
  }
  return { status: error ? ("failed" as const) : ("success" as const), httpStatus, error, durationMs: Date.now() - started };
}

/** One signed attempt, recorded in the history. The caller has already checked who may learn about it. */
export async function deliverWebhook(db: Queryable, key: () => Buffer, target: DeliveryTarget, payload: WebhookPayload, options: DeliveryOptions & { deliveryId?: string } = {}): Promise<WebhookDelivery> {
  const deliveryId = options.deliveryId ?? randomUUID();
  const result = await attempt(key, target, deliveryId, payload, options);
  const { rows } = await db.query<Row>(
    `INSERT INTO webhook_deliveries (webhook_id, workspace_id, event, delivery_id, payload, status, http_status, error, duration_ms)
     VALUES ($1,$2,$3,$4,$5::jsonb,$6,$7,$8,$9) RETURNING ${DELIVERY}`,
    [target.id, target.workspace_id, payload.event, deliveryId, JSON.stringify(payload), result.status, result.httpStatus, result.error, result.durationMs],
  );
  await db.query(
    `DELETE FROM webhook_deliveries WHERE webhook_id=$1 AND id NOT IN
       (SELECT id FROM webhook_deliveries WHERE webhook_id=$1 ORDER BY attempted_at DESC, id DESC LIMIT ${MAX_DELIVERIES_PER_WEBHOOK})`,
    [target.id],
  );
  return toDelivery(rows[0]);
}

// ---------------------------------------------------------------------------
// Who may learn about an event.
// ---------------------------------------------------------------------------

export type WebhookRepo = { id: string; name: string };
export type AccessDeps = {
  /** Rules at the tip of the default branch, read now. `null` or a rejection suppresses the delivery. */
  acl: (repoId: string) => Promise<AclSnapshot | null>;
  /** Directory name of a workspace admin in that repository; `null` when they are no longer one. */
  personName: (userId: string, acl: AclSnapshot) => Promise<string | null>;
};

async function mayReceive(target: DeliveryTarget, repoId: string, scope: EventScope, access: AccessDeps): Promise<boolean> {
  try {
    const acl = await access.acl(repoId);
    return acl !== null && mayAnnounce(acl, { service: target.as_identity, person: await access.personName(target.authorized_by, acl) }, scope);
  } catch {
    return false;
  }
}

type EmitDeps = { db: Queryable; key: () => Buffer; access: AccessDeps; options?: DeliveryOptions };
type Emission = { data: WebhookData; scope: EventScope };

/**
 * Sends each event to the enabled webhooks subscribed to it whose readers may see everything it
 * touched. A suppressed delivery leaves no trace, not even in the history: the row itself would
 * tell the admin that something happened where they cannot look.
 */
async function emit(deps: EmitDeps, workspaceId: string, repo: WebhookRepo, emissions: Emission[]): Promise<void> {
  const { rows } = await deps.db.query<DeliveryTarget & { events: WebhookEventName[] }>(
    `SELECT ${TARGET}, events FROM workspace_webhooks WHERE workspace_id=$1 AND enabled AND (repo_id IS NULL OR repo_id=$2)`,
    [workspaceId, repo.id],
  );
  // One reading of the rules for the whole change, shared by every webhook and event, and only when
  // one is subscribed. A failed reading is shared too: it suppresses them all.
  let rules: Promise<AclSnapshot | null> | undefined;
  const access: AccessDeps = { ...deps.access, acl: (repoId) => (rules ??= deps.access.acl(repoId)) };
  await Promise.all(rows.flatMap((target) =>
    emissions.filter(({ data }) => target.events.includes(data.event)).map(async ({ data, scope }) => {
      if (!(await mayReceive(target, repo.id, scope, access))) return;
      await deliverWebhook(deps.db, deps.key, target, buildPayload({ workspaceId, repo, data }), deps.options);
    }),
  ));
}

export async function emitRepoChange(deps: EmitDeps, workspaceId: string, repo: WebhookRepo, change: RepoChange): Promise<void> {
  if (!change.paths.length) return;
  // Every event is judged on all the paths of the change, even when it only lists some of them.
  await emit(deps, workspaceId, repo, eventsForChange(change).map((data) => ({ data, scope: { event: data.event, paths: change.paths, headSha: change.headSha } })));
}

export async function emitCiRun(deps: EmitDeps, workspaceId: string, repo: WebhookRepo, data: Extract<WebhookData, { event: "ci_run" }>): Promise<void> {
  await emit(deps, workspaceId, repo, [{ data, scope: { event: "ci_run", paths: [], folders: data.folders } }]);
}

// ---------------------------------------------------------------------------
// Admin actions.
// ---------------------------------------------------------------------------

/** A test carries no repository information, so it needs no read right. */
export async function sendTestDelivery(deps: EmitDeps, workspaceId: string, webhookId: string): Promise<WebhookDelivery | null> {
  const target = await deliveryTarget(deps.db, workspaceId, webhookId);
  return target ? deliverWebhook(deps.db, deps.key, target, pingPayload(workspaceId), deps.options) : null;
}

/** Sends a recorded payload again, after the same check against today's rules. `null` also covers "no longer allowed". */
export async function redeliver(deps: EmitDeps, workspaceId: string, webhookId: string, deliveryRowId: string): Promise<WebhookDelivery | null> {
  const target = await deliveryTarget(deps.db, workspaceId, webhookId);
  if (!target) return null;
  const { rows: [row] } = await deps.db.query<{ delivery_id: string; payload: WebhookPayload }>(
    "SELECT delivery_id, payload FROM webhook_deliveries WHERE workspace_id=$1 AND webhook_id=$2 AND id=$3",
    [workspaceId, webhookId, deliveryRowId],
  );
  if (!row) return null;
  if (row.payload.event !== "ping") {
    const data = payloadData(row.payload);
    const repoId = row.payload.repository?.id;
    if (!data || !repoId || (target.repo_id && target.repo_id !== repoId)) return null;
    const scope: EventScope = data.event === "ci_run" ? { event: data.event, paths: [], folders: data.folders } : { event: data.event, paths: data.paths };
    if (!(await mayReceive(target, repoId, scope, deps.access))) return null;
  }
  return deliverWebhook(deps.db, deps.key, target, row.payload, { ...deps.options, deliveryId: row.delivery_id });
}
