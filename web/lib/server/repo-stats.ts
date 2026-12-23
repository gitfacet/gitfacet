import "server-only";
import { repoStats, type RepoStats } from "@/lib/repo-stats";
import type { RepoRecord, WorkspaceRow } from "@/lib/store";
import { query } from "./db";
import { pullsFor } from "./pulls";
import { readTeamDirectory } from "./reader";

/** The stats of a repository of `workspace`, for the signed-in person `userId`, with their own rights. */
export function loadRepoStats(workspace: WorkspaceRow, repo: RepoRecord, userId: string): Promise<RepoStats> {
  return repoStats({
    async hasOpenPulls() {
      const { rows } = await query("SELECT 1 FROM pull_requests WHERE workspace_id=$1 AND repo_id=$2 AND state='open' LIMIT 1", [workspace.id, repo.id]);
      return rows.length > 0;
    },
    async countReadablePulls() {
      const run = await pullsFor(workspace.slug, repo.id, userId);
      return ((await run(undefined, { action: "list", state: "open" })) as { total: number }).total;
    },
    directory: () => readTeamDirectory(repo, workspace.slug),
    onError: (what, error) => console.error(`repo stats: ${what}:`, error.message),
  });
}
