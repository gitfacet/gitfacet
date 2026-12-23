import { pollSchema } from "@/lib/ci-runner-pools";
import { leaseJob } from "@/lib/server/ci-runner-pools";
import { getPool } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { jsonNoStore } from "@/lib/server/http";
import { authenticateRunner, readRunnerBody } from "@/lib/server/runner-auth";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const body = await readRunnerBody(req);
  const runner = body && await authenticateRunner(req, body.raw, getPool(), requireEnv("BETTER_AUTH_SECRET"));
  if (!runner) return jsonNoStore({ error: "unauthorized" }, 401);
  const parsed = pollSchema.safeParse(body.json);
  if (!parsed.success) return jsonNoStore({ error: "invalid_request" }, 400);
  const lease = await leaseJob(getPool(), runner, parsed.data.capabilities?.docker === true);
  return lease ? jsonNoStore(lease) : new Response(null, { status: 204, headers: { "Cache-Control": "no-store" } });
}
