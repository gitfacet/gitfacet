import { syncCiCheckRun } from "@/lib/server/ci-check-runs";
import { z } from "zod";
import { checkInternalSecret, checkRequestSignature, claimInternalNonce, parseSigningRequired, readLimited } from "@/lib/internal-api";
import { getPool, query, withTransaction } from "@/lib/server/db";
import { requireEnv } from "@/lib/server/env";
import { issuerUrl } from "@/lib/server/auth";
import { readableRepo } from "@/lib/server/repo-write";
import { parseCiWorkflow, matchesJobPaths, workflowDir } from "@/lib/ci-workflow";
import { authorizeDispatch } from "@/lib/ci-dispatch";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo } from "@/lib/ci-runners";
import { ciRunnerClient, recordCiRunnerRepo } from "@/lib/server/ci-runners";
import { runnerTarget, runnerErrorResponse, declaredSecrets } from "@/lib/server/ci-secrets";
import { expireTimedOutCiRuns } from "@/lib/server/ci-db";
import { reconcileRepositoryCiSecrets } from "@/lib/server/ci-reconcile";

const requestSchema = z.strictObject({
  trigger_event: z.enum(["push:main", "push:branch", "pull_request"]), repo_id: z.string().optional(), ref: z.string().min(1), head_sha: z.string().regex(/^[0-9a-f]{40}$/), trigger_identity: z.string().min(1), changed_paths: z.array(z.string()).max(4096).default([]), unmerged_commits: z.array(z.string().regex(/^[0-9a-f]{40}$/)).max(512).default([]), unmerged_commits_truncated: z.boolean().default(false), permissions_changed: z.boolean().default(false), pr_number: z.number().int().positive().optional(), explicitApproval: z.boolean().default(false), explicit_head_sha: z.string().regex(/^[0-9a-f]{40}$/).optional(),
});
const envelopeSchema = z.strictObject({ workspace: z.string().uuid(), repo: z.string().min(1), sub: z.string(), iss: z.string(), request: requestSchema });

export async function POST(req: Request) {
  const env = { current: process.env.INTERNAL_API_SECRET, previous: process.env.INTERNAL_API_SECRET_PREVIOUS, signingRequired: parseSigningRequired(process.env.INTERNAL_API_SIGNING_REQUIRED) };
  if (!checkInternalSecret(req.headers.get("authorization"), env)) return Response.json({ error: "unauthorized" }, { status: 401 });
  if ((req.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return Response.json({ error: "invalid_request" }, { status: 400 });
  const raw = await readLimited(req, 512 * 1024); const signed = ["x-gitfacet-timestamp", "x-gitfacet-nonce", "x-gitfacet-signature"].some((name) => req.headers.has(name));
  if (!raw || (env.signingRequired || signed) && !checkRequestSignature(req, raw, env)) return Response.json({ error: "unauthorized" }, { status: 401 });
  if ((env.signingRequired || signed) && !(await claimInternalNonce(getPool(), requireEnv("BETTER_AUTH_SECRET"), req))) return Response.json({ error: "unauthorized" }, { status: 401 });
  let envelope: z.infer<typeof envelopeSchema>;
  try { const parsed = envelopeSchema.safeParse(JSON.parse(new TextDecoder().decode(raw))); if (!parsed.success || parsed.data.iss !== issuerUrl()) return Response.json({ error: "not_found" }, { status: 404 }); envelope = parsed.data; } catch { return Response.json({ error: "invalid_request" }, { status: 400 }); }
  const { rows: [row] } = await query<any>(`SELECT w.id AS workspace_id,w.org_id,w.slug,w.ci_monthly_minutes_limit,r.* FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id WHERE w.id=$1 AND (lower(r.github_repo)=lower($2) OR lower(coalesce(r.storage_org,'') || '/' || coalesce(r.storage_repo_name,''))=lower($2))`, [envelope.workspace, envelope.repo]);
  if (!row) return Response.json({ error: "not_found" }, { status: 404 });
  const targetRepo = await readableRepo(row.org_id, row.id); if (targetRepo instanceof Response) return Response.json({ error: "not_found" }, { status: 404 });
  await expireTimedOutCiRuns(row.id);
  if (envelope.request.trigger_event === "push:main" && envelope.request.permissions_changed) void reconcileRepositoryCiSecrets(row.slug, row.id).catch(() => undefined);
  const head = await targetRepo.deps.loadHead();
  const workflows = head.model.entries.filter((entry) => entry.type === "file").map((entry) => ({ path: entry.path, dir: workflowDir(entry.path) })).filter((entry): entry is { path: string; dir: string } => entry.dir !== null);
  const created: unknown[] = [];
  for (const wf of workflows) {
    let parsed; try { parsed = parseCiWorkflow(wf.path, await targetRepo.deps.readText(head.sha, wf.path), wf.dir); } catch { continue; }
    for (const [name, job] of Object.entries(parsed.jobs)) {
      if (!job.on.includes(envelope.request.trigger_event) || !matchesJobPaths(wf.dir, job.paths, envelope.request.changed_paths)) continue;
      const baseTarget = await runnerTarget(targetRepo.repo, job.secrets_from ?? "").catch(runnerErrorResponse);
      if (baseTarget instanceof Response) return baseTarget;
      const runner = { repoName: job.secrets_from ? deriveSecretRunnerRepo(row.workspace_id, row.id, job.secrets_from) : deriveNoSecretRunnerRepo(row.workspace_id, row.id), org: baseTarget.org, installationId: baseTarget.installationId };
      const pusherRows = envelope.request.unmerged_commits.length ? (await query("SELECT commit_sha,pusher_identity FROM ci_branch_pushers WHERE repo_id=$1 AND commit_sha=ANY($2::text[])", [row.id, envelope.request.unmerged_commits])).rows : [];
      const result = await withTransaction(async (tx) => {
        await tx.query("SELECT pg_advisory_xact_lock(hashtext($1))", [`ci:${row.workspace_id}`]);
        const usage = await tx.query<{ used: number; reserved: number }>("SELECT COALESCE(SUM(ci_minutes_used),0)::int AS used, COALESCE(SUM(ci_minutes_reserved),0)::int AS reserved FROM ci_runs WHERE workspace_id=$1 AND created_at >= date_trunc('month', now())", [row.workspace_id]);
        const auth = authorizeDispatch({ model: { ...head.model, workspaceId: row.workspace_id, repoId: row.id, workspace: { id: row.workspace_id, ci_monthly_minutes_limit: Number(row.ci_monthly_minutes_limit) } }, job: { ...job, id: name }, workflowDir: wf.dir, workspaceId: row.workspace_id, repoId: row.id, ref: envelope.request.ref, headSha: envelope.request.head_sha, triggerEvent: envelope.request.trigger_event, triggerIdentity: envelope.request.trigger_identity, unmergedCommits: envelope.request.unmerged_commits, unmergedCommitsTruncated: envelope.request.unmerged_commits_truncated, branchPushers: pusherRows as { commit_sha: string; pusher_identity: string }[], explicitApproval: envelope.request.explicitApproval && envelope.request.explicit_head_sha === envelope.request.head_sha, runner, monthlyLimit: Number(row.ci_monthly_minutes_limit), usedThisMonth: Number(usage.rows[0]?.used ?? 0), inFlightReserved: Number(usage.rows[0]?.reserved ?? 0), pr_number: envelope.request.pr_number });
        const run = auth.run;
        await tx.query(`INSERT INTO ci_runs(job_id,workspace_id,repo_id,trigger_event,ref,head_sha,job_name,workflow_dir,workflow_digest,secrets_from,trigger_identity,branch_pushers,agent_identity,runner_repo,runner_org,runner_installation_id,log_scope_folders,status,conclusion,reason,claim_deadline,timeout_minutes,ci_minutes_reserved,ci_minutes_used,pr_number) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12::jsonb,$13,$14,$15,$16,$17::jsonb,$18,$19,$20,$21,$22,$23,$24,$25)`, [run.job_id, run.workspace_id, run.repo_id, run.trigger_event, run.ref, run.head_sha, run.job_name, run.workflow_dir, run.workflow_digest, run.secrets_from ?? null, run.trigger_identity, JSON.stringify(run.branch_pushers), run.agent_identity, run.runner_repo, run.runner_org, run.runner_installation_id, JSON.stringify(run.log_scope_folders), run.status, run.conclusion ?? (run.status === "skipped" ? "skipped" : null), run.reason ?? null, run.claim_deadline, run.timeout_minutes, run.ci_minutes_reserved, run.ci_minutes_used, run.pr_number ?? null]);
        await syncCiCheckRun(tx, run);
        return { auth, run };
      });
      created.push(result.run);
      if (result.auth.dispatched) {
        let stage = "provision";
        try {
          const names = job.secrets_from ? declaredSecrets(head.model, job.secrets_from) : [];
          await ciRunnerClient().provisionRunner(runner, !job.secrets_from, names);
          stage = "record";
          await recordCiRunnerRepo(row.id, runner);
          stage = "dispatch";
          await ciRunnerClient().dispatchWorkflow(runner, result.run.job_id);
        } catch (error) {
          const status = (error as { status?: unknown })?.status;
          const safeKinds = ["StorageRateLimitError", "StorageAppRejectedError", "StorageForbiddenError", "StorageValidationError", "RunnerRepoNotFoundError"];
          console.error("CI dispatch failed", {
            jobId: result.run.job_id, stage,
            status: typeof status === "number" ? status : undefined,
            kind: error instanceof Error && safeKinds.includes(error.name) ? error.name : "RunnerError",
          });
          await withTransaction(async (tx) => {
            const cancelled = await tx.query("UPDATE ci_runs SET status='cancelled',conclusion='cancelled',ci_minutes_reserved=0,finished_at=now() WHERE job_id=$1 AND status='queued'", [result.run.job_id]);
            if (cancelled.rowCount) {
              result.run.status = "cancelled";
              await syncCiCheckRun(tx, result.run);
            }
          });
        }
      }
    }
  }
  return Response.json({ ok: true, runs: created.map((run: any) => ({ job_id: run.job_id, status: run.status })) });
}
