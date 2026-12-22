// Workspace security audit log (ADR-032), pure logic: what may be stored, filters and CSV export.
import { createHmac } from "node:crypto";
import { z } from "zod";

export type AuditActorType = "user" | "service" | "system";
export type AuditEventInput = {
  workspaceId: string;
  actorId: string;
  actorType: AuditActorType;
  action: string;
  resourceType: string;
  resourceId?: string | null;
  metadata?: Record<string, unknown>;
  ipHash?: string | null;
};
export type AuditEvent = {
  id: string;
  actor_id: string;
  actor_type: AuditActorType;
  action: string;
  resource_type: string;
  resource_id: string | null;
  metadata: Record<string, unknown>;
  ip_hash: string | null;
  created_at: string;
};

export const AUDIT_METADATA_MAX_BYTES = 8 * 1024;
const MAX_DEPTH = 4;
const MAX_ITEMS = 100;
const MAX_STRING = 512;
const SENSITIVE_KEY = /secret|token|password|key|authorization|cookie|private|ciphertext/i;

function clean(value: unknown, depth: number): unknown {
  if (value === null || typeof value === "boolean") return value;
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "string") return value.length > MAX_STRING ? `${value.slice(0, MAX_STRING)}…` : value;
  if (typeof value !== "object" || depth >= MAX_DEPTH) return undefined;
  if (Array.isArray(value)) return value.slice(0, MAX_ITEMS).map((v) => clean(v, depth + 1) ?? null);
  const out: Record<string, unknown> = {};
  for (const [name, v] of Object.entries(value).slice(0, MAX_ITEMS)) {
    if (SENSITIVE_KEY.test(name)) continue;
    const kept = clean(v, depth + 1);
    if (kept !== undefined) out[name] = kept;
  }
  return out;
}

/** Metadata safe to keep forever: no secret-looking key at any depth, bounded depth and 8 KiB of JSON. */
export function sanitizeAuditMetadata(metadata: Record<string, unknown> = {}): Record<string, unknown> {
  const out = clean(metadata, 0) as Record<string, unknown>;
  return Buffer.byteLength(JSON.stringify(out)) > AUDIT_METADATA_MAX_BYTES ? { truncated: true } : out;
}

/**
 * Keyed SHA-256 of an address, to tell whether two events came from the same place. Keyed because
 * the whole IPv4 space can be hashed in minutes. `null` when the address is unknown.
 */
export function hashAuditIp(ip: string, serverSecret: string | undefined): string | null {
  if (!ip || ip === "unknown" || !serverSecret) return null;
  return createHmac("sha256", serverSecret).update(`gitfacet/audit-ip/v1:${ip}`).digest("hex");
}

// ---------------------------------------------------------------------------
// Reading: filters, pages, CSV.
// ---------------------------------------------------------------------------

export const AUDIT_PAGE_DEFAULT = 50;
export const AUDIT_PAGE_MAX = 5_000;

const cursorSchema = z.tuple([z.string().regex(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{6}Z$/), z.uuid()]);
export type AuditCursor = z.infer<typeof cursorSchema>;

export const encodeAuditCursor = (cursor: AuditCursor) => Buffer.from(cursor.join("|")).toString("base64url");
const cursorParam = z.string().max(200).transform((raw, ctx): AuditCursor => {
  const parsed = cursorSchema.safeParse(Buffer.from(raw, "base64url").toString("utf8").split("|"));
  if (parsed.success) return parsed.data;
  ctx.addIssue({ code: "custom", message: "invalid cursor" });
  return z.NEVER;
});

const name = z.string().min(1).max(128);
const instant = z.union([z.iso.datetime({ offset: true }), z.iso.date()]);
export const auditQuerySchema = z.strictObject({
  format: z.enum(["json", "csv"]).default("json"),
  action: name.optional(),
  actor_id: name.optional(),
  resource_type: name.optional(),
  from: instant.optional(),
  to: instant.optional(),
  cursor: cursorParam.optional(),
  limit: z.coerce.number().int().min(1).max(AUDIT_PAGE_MAX).default(AUDIT_PAGE_DEFAULT),
});
export type AuditQuery = z.infer<typeof auditQuerySchema>;

const CSV_COLUMNS = ["created_at", "actor_type", "actor_id", "action", "resource_type", "resource_id", "metadata", "ip_hash", "id"] as const;

/** One CSV cell. A value a spreadsheet could run as a formula is prefixed with `'`. */
export function csvCell(value: unknown): string {
  const text = value === null || value === undefined ? "" : typeof value === "string" ? value : JSON.stringify(value);
  const safe = /^\s*['=+\-@]|^[\t\r\n]/.test(text) ? `'${text}` : text;
  return `"${safe.replaceAll('"', '""')}"`;
}

export function auditCsv(events: AuditEvent[]): string {
  return [CSV_COLUMNS.join(","), ...events.map((e) => CSV_COLUMNS.map((c) => csvCell(e[c])).join(","))].join("\r\n") + "\r\n";
}
