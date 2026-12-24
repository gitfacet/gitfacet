import { claimFailure } from "@/lib/ci-claim-main";
import { poolClaimSchema } from "@/lib/ci-runner-pools";
import { claimPoolJob } from "@/lib/server/ci-pool-claim";
import { getPool } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { jsonNoStore } from "@/lib/server/http";
import { authenticateRunner, readRunnerBody } from "@/lib/server/runner-auth";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  try {
    const body = await readRunnerBody(req);
    const runner = body && await authenticateRunner(req, body.raw, getPool(), requireEnv("BETTER_AUTH_SECRET"));
    if (!runner) return jsonNoStore({ error: "unauthorized" }, 401);
    const parsed = poolClaimSchema.safeParse(body.json);
    if (!parsed.success) return jsonNoStore({ error: "invalid_request" }, 400);
    return jsonNoStore(await claimPoolJob(runner, parsed.data));
  } catch (error) {
    const { status, body } = claimFailure(error);
    return jsonNoStore(body, status);
  }
}
