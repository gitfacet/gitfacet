import type { CiInstallation } from "../ci-runner-settings.ts";
import type { Queryable } from "./db.ts";

const ownedOrganization = `SELECT i.account_id FROM github_installations i
  WHERE i.workspace_id=w.id AND i.account_type='Organization' AND i.status='active'
    AND lower(i.account_login)=lower($2)`;

export function ciRunnerBindings(db: Queryable) {
  return {
    async ownedAccountId(orgId: string, login: string) {
      const result = await db.query<{ account_id: string }>(
        `SELECT ( ${ownedOrganization} ) AS account_id FROM workspaces w WHERE w.org_id=$1`,
        [orgId, login],
      );
      const id = Number(result.rows[0]?.account_id);
      return Number.isSafeInteger(id) && id > 0 ? id : null;
    },

    // Manual connections recheck the same account at write time. OAuth proves
    // ownership directly, without linking the CI App to the source repository App.
    async save(orgId: string, runner: CiInstallation | null, manualAccountId: number | null) {
      try {
        const result = await db.query(
          `UPDATE workspaces w SET ci_runner_org=$2, ci_runner_installation_id=$3
           WHERE w.org_id=$1 AND ($4::bigint IS NULL OR EXISTS (${ownedOrganization} AND i.account_id=$4))`,
          [orgId, runner?.org ?? null, runner?.installationId ?? null, manualAccountId],
        );
        return result.rowCount === 1;
      } catch (error) {
        const dbError = error as { code?: string; constraint?: string };
        if (dbError?.code === "23505" && dbError.constraint === "workspaces_ci_runner_installation_uidx") return false;
        throw error;
      }
    },
  };
}
