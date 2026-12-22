import { type MergeProtectionInput, type MergeProtectionPolicy } from "../pulls.ts";
import { saveableMergeProtectionPolicySchema } from "../pull-protection-settings.ts";
import { PullError } from "../pull-store.ts";
import type { Queryable } from "./db.ts";

const columns = `enabled, protected_paths, require_third_party_approval, require_green_ci, required_approvals,
       require_resolved_threads, required_checks, require_pull_request_on_default_branch`;

export type StoredPullProtection = { repoId: string; policy: MergeProtectionPolicy };

function parsePolicy(row: Record<string, unknown>): MergeProtectionPolicy {
  const parsed = saveableMergeProtectionPolicySchema.safeParse({
    enabled: row.enabled,
    protectedPaths: row.protected_paths,
    requireThirdPartyApproval: row.require_third_party_approval,
    requireGreenCi: row.require_green_ci,
    requiredApprovals: row.required_approvals,
    requireResolvedThreads: row.require_resolved_threads,
    requiredChecks: row.required_checks,
    requirePullRequestOnDefaultBranch: row.require_pull_request_on_default_branch,
  });
  if (!parsed.success) throw new PullError(500, "merge_protection_invalid");
  return parsed.data;
}

export async function loadMergeProtection(db: Queryable, workspaceId: string, repoId: string): Promise<MergeProtectionPolicy | null> {
  const { rows } = await db.query<Record<string, unknown>>(
    `SELECT ${columns}
       FROM pull_merge_protections WHERE workspace_id=$1 AND repo_id=$2`,
    [workspaceId, repoId],
  );
  return rows[0] ? parsePolicy(rows[0]) : null;
}

export async function listMergeProtections(db: Queryable, workspaceId: string): Promise<StoredPullProtection[]> {
  const { rows } = await db.query<Record<string, unknown>>(
    `SELECT repo_id, ${columns}
       FROM pull_merge_protections WHERE workspace_id=$1 ORDER BY repo_id`,
    [workspaceId],
  );
  return rows.map((row) => ({ repoId: String(row.repo_id), policy: parsePolicy(row) }));
}

export async function ownsWorkspaceRepo(db: Queryable, orgId: string, repoId: string): Promise<boolean> {
  const { rows } = await db.query(
    `SELECT 1 FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id
      WHERE w.org_id=$1 AND r.id=$2`,
    [orgId, repoId],
  );
  return rows.length > 0;
}

export async function saveMergeProtection(
  db: Queryable,
  workspaceId: string,
  repoId: string,
  policy: MergeProtectionInput,
  updatedBy: string,
): Promise<void> {
  const parsed = saveableMergeProtectionPolicySchema.safeParse(policy);
  if (!parsed.success) throw new PullError(400, "invalid_request");
  await db.query(
    `INSERT INTO pull_merge_protections
       (workspace_id, repo_id, ${columns}, updated_at, updated_by)
     VALUES ($1,$2,$3,$4::jsonb,$5,$6,$7,$8,$9::jsonb,$10,now(),$11)
     ON CONFLICT (workspace_id, repo_id) DO UPDATE SET
       enabled=EXCLUDED.enabled,
       protected_paths=EXCLUDED.protected_paths,
       require_third_party_approval=EXCLUDED.require_third_party_approval,
       require_green_ci=EXCLUDED.require_green_ci,
       required_approvals=EXCLUDED.required_approvals,
       require_resolved_threads=EXCLUDED.require_resolved_threads,
       required_checks=EXCLUDED.required_checks,
       require_pull_request_on_default_branch=EXCLUDED.require_pull_request_on_default_branch,
       updated_at=now(),
       updated_by=EXCLUDED.updated_by`,
    [
      workspaceId,
      repoId,
      parsed.data.enabled,
      JSON.stringify(parsed.data.protectedPaths),
      parsed.data.requireThirdPartyApproval,
      parsed.data.requireGreenCi,
      parsed.data.requiredApprovals,
      parsed.data.requireResolvedThreads,
      JSON.stringify(parsed.data.requiredChecks),
      parsed.data.requirePullRequestOnDefaultBranch,
      updatedBy,
    ],
  );
}

export async function deleteMergeProtection(db: Queryable, workspaceId: string, repoId: string): Promise<void> {
  await db.query("DELETE FROM pull_merge_protections WHERE workspace_id=$1 AND repo_id=$2", [workspaceId, repoId]);
}
