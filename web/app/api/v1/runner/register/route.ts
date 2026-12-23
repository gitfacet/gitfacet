import { POLL_INTERVAL_MS, registerSchema } from "@/lib/ci-runner-pools";
import { registerRunner } from "@/lib/server/ci-runner-pools";
import { withTransaction } from "@/lib/server/db";
import { jsonNoStore } from "@/lib/server/http";
import { readRunnerBody } from "@/lib/server/runner-auth";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const body = await readRunnerBody(req);
  const parsed = registerSchema.safeParse(body?.json);
  if (!parsed.success) return jsonNoStore({ error: "invalid_request" }, 400);
  const runner = await withTransaction((tx) => registerRunner(tx, parsed.data));
  if (!runner) return jsonNoStore({ error: "registration_refused" }, 403);
  return jsonNoStore({ ...runner, poll_interval_ms: POLL_INTERVAL_MS });
}
