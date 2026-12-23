import { encodeAuditCursor, sanitizeAuditMetadata, type AuditEvent, type AuditEventInput, type AuditQuery } from "../audit-log.ts";
import type { Queryable } from "./db.ts";

/**
 * Appends one event. Never throws: losing a line of the log must not undo or fail the change it
 * describes. The failure is logged without the event's content.
 */
export async function recordAuditEvent(db: Queryable, event: AuditEventInput): Promise<boolean> {
  try {
    await db.query(
      `INSERT INTO workspace_audit_events (workspace_id, actor_id, actor_type, action, resource_type, resource_id, metadata, ip_hash)
       VALUES ($1,$2,$3,$4,$5,$6,$7::jsonb,$8)`,
      [event.workspaceId, event.actorId, event.actorType, event.action, event.resourceType, event.resourceId ?? null, JSON.stringify(sanitizeAuditMetadata(event.metadata)), event.ipHash ?? null],
    );
    return true;
  } catch (error) {
    console.error("audit: event not recorded", { action: event.action, code: (error as { code?: unknown })?.code });
    return false;
  }
}

export type AuditPage = { events: AuditEvent[]; nextCursor: string | null };

/** Newest first. A date without a time in `to` includes that whole day (UTC). */
export async function listAuditEvents(db: Queryable, workspaceId: string, query: Omit<AuditQuery, "format">): Promise<AuditPage> {
  const params: unknown[] = [workspaceId];
  const where = ["workspace_id = $1"];
  const add = (condition: (...refs: string[]) => string, ...values: unknown[]) => {
    where.push(condition(...values.map((v) => `$${params.push(v)}`)));
  };
  if (query.action) add((p) => `action = ${p}`, query.action);
  if (query.actor_id) add((p) => `actor_id = ${p}`, query.actor_id);
  if (query.resource_type) add((p) => `resource_type = ${p}`, query.resource_type);
  if (query.from) add((p) => `created_at >= ${p}::timestamptz`, query.from.includes("T") ? query.from : `${query.from}T00:00:00Z`);
  if (query.to?.includes("T")) add((p) => `created_at <= ${p}::timestamptz`, query.to);
  else if (query.to) add((p) => `created_at < ${p}::timestamptz + interval '1 day'`, `${query.to}T00:00:00Z`);
  if (query.cursor) add((at, id) => `(created_at, id) < (${at}::timestamptz, ${id}::uuid)`, ...query.cursor);
  const { rows } = await db.query<AuditEvent & Record<string, unknown>>(
    `SELECT id, actor_id, actor_type, action, resource_type, resource_id, metadata, ip_hash,
            to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS created_at
       FROM workspace_audit_events WHERE ${where.join(" AND ")}
      ORDER BY workspace_audit_events.created_at DESC, id DESC LIMIT $${params.push(query.limit + 1)}`,
    params,
  );
  const events = rows.slice(0, query.limit);
  const last = events.at(-1);
  return { events, nextCursor: rows.length > query.limit && last ? encodeAuditCursor([last.created_at, last.id]) : null };
}
