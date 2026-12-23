// Webhook administration: workspace admins of the active organization only, Origin checked on
// every write. The signing secret appears in one answer, the one that creates the webhook.
import { z } from "zod";
import { checkOrigin, isAdmin, type ApiResult, type OrgSession } from "./org.ts";
import { parseWebhookUrl, WEBHOOK_EVENTS, WebhookError } from "./webhooks.ts";
import type { Webhook, WebhookDelivery, WebhookInput } from "./server/webhooks.ts";

const url = z.string().max(2048).transform((raw, ctx) => {
  try {
    return parseWebhookUrl(raw.trim()).href;
  } catch (error) {
    ctx.addIssue({ code: "custom", message: error instanceof WebhookError ? error.code : "invalid_url" });
    return z.NEVER;
  }
});
const fields = {
  repo_id: z.uuid().nullable(),
  url,
  as_identity: z.string().max(64).regex(/^agent-[a-z0-9._-]+$/),
  events: z.array(z.enum(WEBHOOK_EVENTS)).min(1).transform((events) => WEBHOOK_EVENTS.filter((e) => events.includes(e))),
  enabled: z.boolean(),
};
const createSchema = z.strictObject({ ...fields, repo_id: fields.repo_id.default(null), enabled: fields.enabled.default(true) });
const patchSchema = z.strictObject(fields).partial().refine((patch) => Object.keys(patch).length > 0);
const deliverySchema = z.discriminatedUnion("action", [
  z.strictObject({ action: z.literal("test") }),
  z.strictObject({ action: z.literal("redeliver"), id: z.uuid() }),
]);

export type WebhookSettingsDeps = {
  session: OrgSession | null;
  appUrl?: string;
  workspaceId: (orgId: string) => Promise<string | null>;
  ownsRepo: (orgId: string, repoId: string) => Promise<boolean>;
  list: (workspaceId: string) => Promise<Webhook[]>;
  get: (workspaceId: string, id: string) => Promise<Webhook | null>;
  create: (workspaceId: string, userId: string, input: WebhookInput) => Promise<{ webhook: Webhook; secret: string } | null>;
  update: (workspaceId: string, id: string, userId: string, patch: Partial<WebhookInput>) => Promise<Webhook | null>;
  remove: (workspaceId: string, id: string) => Promise<boolean>;
  deliveries: (workspaceId: string, id: string) => Promise<WebhookDelivery[]>;
  test: (workspaceId: string, id: string) => Promise<WebhookDelivery | null>;
  redeliver: (workspaceId: string, id: string, deliveryRowId: string) => Promise<WebhookDelivery | null>;
  audit: (action: string, webhookId: string, metadata?: Record<string, unknown>) => Promise<unknown>;
};

const fail = (status: number, error: string): ApiResult => ({ status, body: { error } });
const NOT_FOUND = () => fail(404, "not_found");
const isJson = (req: Request) => req.headers.get("content-type")?.split(";")[0].trim().toLowerCase() === "application/json";

type Admin = { orgId: string; userId: string; workspaceId: string };

async function guard(req: Request, deps: WebhookSettingsDeps): Promise<Admin | ApiResult> {
  if ((req.method !== "GET" || req.headers.has("origin")) && !checkOrigin(req.headers.get("origin"), deps.appUrl)) {
    return fail(403, "bad_origin");
  }
  const session = deps.session;
  if (!session?.orgId) return fail(403, "forbidden");
  if (!isAdmin(session)) return fail(403, "not_admin");
  if (req.method !== "GET" && req.method !== "DELETE" && !isJson(req)) return fail(400, "invalid_request");
  const workspaceId = await deps.workspaceId(session.orgId);
  return workspaceId ? { orgId: session.orgId, userId: session.userId, workspaceId } : NOT_FOUND();
}

/** A refused destination says which rule refused it; every other mistake is `invalid_request`. */
function invalid(error: z.ZodError): ApiResult {
  const issue = error.issues.find((i) => i.path[0] === "url");
  return fail(400, issue ? (issue.message === "address_blocked" ? "address_blocked" : "invalid_url") : "invalid_request");
}

/** Destinations often carry a credential in their path or query: only the host is logged. */
const auditable = (w: Webhook) => ({ host: new URL(w.url).host, repo_id: w.repo_id, as_identity: w.as_identity, events: w.events, enabled: w.enabled });

/** GET and POST on the collection. */
export async function webhookCollection(req: Request, deps: WebhookSettingsDeps): Promise<ApiResult> {
  const admin = await guard(req, deps);
  if ("status" in admin) return admin;
  if (req.method === "GET") return { status: 200, body: { webhooks: await deps.list(admin.workspaceId) } };
  if (req.method !== "POST") return fail(405, "method_not_allowed");
  const parsed = createSchema.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return invalid(parsed.error);
  if (parsed.data.repo_id && !(await deps.ownsRepo(admin.orgId, parsed.data.repo_id))) return NOT_FOUND();
  const created = await deps.create(admin.workspaceId, admin.userId, parsed.data);
  if (!created) return fail(409, "too_many_webhooks");
  await deps.audit("webhook.created", created.webhook.id, auditable(created.webhook));
  return { status: 201, body: created };
}

/** GET, PATCH and DELETE on one webhook. */
export async function webhookItem(req: Request, id: string, deps: WebhookSettingsDeps): Promise<ApiResult> {
  const admin = await guard(req, deps);
  if ("status" in admin) return admin;
  if (!z.uuid().safeParse(id).success) return NOT_FOUND();
  if (req.method === "GET") {
    const webhook = await deps.get(admin.workspaceId, id);
    return webhook ? { status: 200, body: { webhook } } : NOT_FOUND();
  }
  if (req.method === "DELETE") {
    if (!(await deps.remove(admin.workspaceId, id))) return NOT_FOUND();
    await deps.audit("webhook.deleted", id);
    return { status: 200, body: { ok: true } };
  }
  if (req.method !== "PATCH") return fail(405, "method_not_allowed");
  const parsed = patchSchema.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return invalid(parsed.error);
  if (parsed.data.repo_id && !(await deps.ownsRepo(admin.orgId, parsed.data.repo_id))) return NOT_FOUND();
  const webhook = await deps.update(admin.workspaceId, id, admin.userId, parsed.data);
  if (!webhook) return NOT_FOUND();
  await deps.audit("webhook.updated", id, { ...auditable(webhook), changed: Object.keys(parsed.data) });
  return { status: 200, body: { webhook } };
}

/** GET the history of one webhook, POST a test or a redelivery. */
export async function webhookDeliveries(req: Request, id: string, deps: WebhookSettingsDeps): Promise<ApiResult> {
  const admin = await guard(req, deps);
  if ("status" in admin) return admin;
  if (!z.uuid().safeParse(id).success || !(await deps.get(admin.workspaceId, id))) return NOT_FOUND();
  if (req.method === "GET") return { status: 200, body: { deliveries: await deps.deliveries(admin.workspaceId, id) } };
  if (req.method !== "POST") return fail(405, "method_not_allowed");
  const parsed = deliverySchema.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return fail(400, "invalid_request");
  const delivery = parsed.data.action === "test" ? await deps.test(admin.workspaceId, id) : await deps.redeliver(admin.workspaceId, id, parsed.data.id);
  if (!delivery) return NOT_FOUND();
  await deps.audit(parsed.data.action === "test" ? "webhook.tested" : "webhook.redelivered", id, { event: delivery.event, status: delivery.status });
  return { status: 200, body: { delivery } };
}
