import "server-only";
import { loadClaimMain, type ClaimRepoRow } from "../ci-claim-main";
import type { CiRun } from "../ci-dispatch";
import type { RepoRecord } from "../store";
import { runnerTarget } from "./ci-secrets";
import { query } from "./db";
import { gatewayUrl } from "./env";
import { findReadyRepo } from "./repo-access";
import { readDepsFor } from "./repo-write";

/** Rights, workflow and clone address at the current head of main. A pool run is bound by its lease instead of a runner target. */
export const loadMain = (run: CiRun) => loadClaimMain<RepoRecord>({
  row: async () => (await query<ClaimRepoRow>("SELECT w.org_id, w.slug, r.* FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id WHERE r.id=$1 AND r.workspace_id=$2", [run.repo_id, run.workspace_id])).rows[0] ?? null,
  repo: findReadyRepo,
  reader: readDepsFor,
  ...(run.runner_provider === "pool" ? {} : { runner: (repo) => runnerTarget(repo, run.secrets_from) }),
  machine: async (_run, sub) => (await query<{ machine_id: string }>("SELECT machine_id FROM workspace_service_accounts WHERE machine_id=$1 AND workspace_id=$2 AND repo_id=$3", [sub, run.workspace_id, run.repo_id])).rows[0]?.machine_id ?? null,
  gatewayUrl,
}, run);
