import { CiClaimRefused } from "@/lib/ci-claim-service";
import { CiJobOidcNotConfiguredError } from "@/lib/ci-job-oidc";
import { poolClaimSchema } from "@/lib/ci-runner-pools";
import { claimPoolJob } from "@/lib/server/ci-pool-claim";
import { getPool } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { jsonNoStore } from "@/lib/server/http";
import { authenticateRunner, readRunnerBody } from "@/lib/server/runner-auth";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const body = await readRunnerBody(req);
  const runner = body && await authenticateRunner(req, body.raw, getPool(), requireEnv("BETTER_AUTH_SECRET"));
  if (!runner) return jsonNoStore({ error: "unauthorized" }, 401);
  const parsed = poolClaimSchema.safeParse(body.json);
  if (!parsed.success) return jsonNoStore({ error: "invalid_request" }, 400);
  try {
    return jsonNoStore(await claimPoolJob(runner, parsed.data));
  } catch (error) {
    if (error instanceof CiClaimRefused) return jsonNoStore({ error: "claim_refused" }, 403);
    // The run stays queued until its deadline.
    if (error instanceof CiJobOidcNotConfiguredError) {
      console.error("CI job identity unavailable:", error.message);
      return jsonNoStore({ error: "ci_job_oidc_not_configured" }, 503);
    }
    throw error;
  }
}
