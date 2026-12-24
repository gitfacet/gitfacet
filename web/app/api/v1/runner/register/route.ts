import { hashAuditIp } from "@/lib/audit-log";
import { POLL_INTERVAL_MS, registerSchema } from "@/lib/ci-runner-pools";
import { clientIP } from "@/lib/client-ip";
import { recordAuditEvent } from "@/lib/server/audit-log";
import { registerRunner } from "@/lib/server/ci-runner-pools";
import { pgPool, withTransaction } from "@/lib/server/db";
import { jsonNoStore } from "@/lib/server/http";
import { readRunnerBody } from "@/lib/server/runner-auth";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const body = await readRunnerBody(req);
  const parsed = registerSchema.safeParse(body?.json);
  if (!parsed.success) return jsonNoStore({ error: "invalid_request" }, 400);
  const registered = await withTransaction((tx) => registerRunner(tx, parsed.data));
  if (!registered) return jsonNoStore({ error: "registration_refused" }, 403);
  const { gave_key, ...runner } = registered;
  const { name, ephemeral, labels = [] } = parsed.data;
  // Outside the transaction: a failed audit line must not undo the registration.
  await recordAuditEvent(pgPool, {
    workspaceId: runner.workspace_id, actorId: runner.runner_id, actorType: "service", action: "runner.registered",
    resourceType: "runner", resourceId: runner.runner_id, metadata: { pool_id: runner.pool_id, name, ephemeral, labels, set_pool_encryption: gave_key },
    ipHash: hashAuditIp(clientIP(req.headers), process.env.BETTER_AUTH_SECRET),
  });
  return jsonNoStore({ ...runner, poll_interval_ms: POLL_INTERVAL_MS });
}
