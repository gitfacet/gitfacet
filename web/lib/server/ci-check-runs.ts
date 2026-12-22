import type { CiRun } from "../ci-dispatch.ts";
import type { Evidence } from "../pull-store.ts";
import { checkEvidenceSchema, MAX_CHECK_PATHS_PER_FRONTIER } from "../pulls.ts";
import type { Queryable } from "./db.ts";

type CheckRun = Pick<CiRun, "workspace_id" | "repo_id" | "pr_number" | "job_id" | "job_name" | "head_sha" |
  "workflow_dir" | "secrets_from" | "log_scope_folders" | "status" | "conclusion">;

// The gateway applies file_role to the parent directory of each image. A bare
// directory would authorize its parent instead. Keep every historical frontier.
export function ciEvidence(run: CheckRun, raw: unknown): Evidence | null {
  const parsed = checkEvidenceSchema.safeParse(raw);
  if (!parsed.success || parsed.data.head !== run.head_sha || !Array.isArray(run.log_scope_folders)) return null;
  const folders = new Set([...run.log_scope_folders, run.workflow_dir]);
  if (run.secrets_from) folders.add(run.secrets_from);
  if (folders.size > MAX_CHECK_PATHS_PER_FRONTIER) return null;
  const scope: string[] = [];
  for (const folder of folders) {
    if (typeof folder !== "string" || (folder && folder.split("/").some(part => !part || part === "." || part === ".."))) return null;
    scope.push(folder ? `${folder}/.permissions` : ".permissions");
  }
  scope.push(run.workflow_dir ? `${run.workflow_dir}/.gitfacet/ci.yaml` : ".gitfacet/ci.yaml");
  const evidence = parsed.data;
  for (const [at, paths] of Object.entries(evidence.images)) {
    evidence.images[at] = [...new Set([...paths, ...scope])].sort();
  }
  // An oversized manifest must hide the check, never omit a requirement.
  return checkEvidenceSchema.safeParse(evidence).data ?? null;
}

export async function syncCiCheckRun(db: Queryable, run: CheckRun): Promise<void> {
  if (!run.pr_number) return;
  const key = [run.workspace_id, run.repo_id, run.pr_number];
  const { rows: [revision] } = await db.query<{ revision: string; evidence: unknown }>(
    `SELECT r.revision, r.evidence FROM pull_revisions r
     JOIN pull_requests p USING (workspace_id, repo_id, number)
     WHERE r.workspace_id=$1 AND r.repo_id=$2 AND r.number=$3 AND r.evidence->>'head'=$4
     ORDER BY (r.revision=p.revision) DESC, r.created_at DESC, r.revision DESC LIMIT 1`,
    [...key, run.head_sha],
  );
  if (!revision) return;
  const inputs = ciEvidence(run, revision.evidence);
  if (!inputs) return;
  const state = run.status === "queued" || run.status === "running" ? run.status : "completed";
  const conclusion = state !== "completed" ? null : run.status === "skipped" ? "skipped" :
    run.conclusion === "success" || run.conclusion === "failure" ? run.conclusion : "cancelled";
  await db.query(
    `INSERT INTO check_runs(workspace_id,repo_id,number,revision,producer,run_key,name,inputs,state,conclusion)
     VALUES($1,$2,$3,$4,'gitfacet-ci',$5,$6,$7,$8,$9)
     ON CONFLICT (workspace_id,repo_id,number,revision,producer,run_key) DO UPDATE
     SET inputs=EXCLUDED.inputs,state=EXCLUDED.state,conclusion=EXCLUDED.conclusion
     WHERE check_runs.state='queued' OR (check_runs.state='running' AND EXCLUDED.state='completed')`,
    [...key, revision.revision, run.job_id, run.job_name, inputs, state, conclusion],
  );
}
