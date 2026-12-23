import Link from "next/link";
import { GitPullRequest, Users } from "lucide-react";
import { loadRepoStats } from "@/lib/server/repo-stats";
import type { RepoRecord, WorkspaceRow } from "@/lib/store";
import { repoReaderPath, repoWebPath } from "@/lib/workspace-paths";

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
const row = "flex shrink-0 flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted-foreground";
const stat = "inline-flex items-center gap-1.5 tabular-nums hover:text-foreground hover:underline";

export function RepoStatsPlaceholder() {
  return <div aria-hidden className="h-4 w-32 shrink-0 animate-pulse rounded bg-muted" />;
}

/** Open pull requests and people of a repository. A number the caller may not know is left out. */
export async function RepoStats({ workspace, repo, userId }: { workspace: WorkspaceRow; repo: RepoRecord; userId: string }) {
  const { openPulls, people } = await loadRepoStats(workspace, repo, userId);
  if (!openPulls && !people) return null;
  return (
    <div className={row}>
      {!!openPulls && (
        <Link href={`${repoWebPath(workspace.slug, repo)}/pulls`} className={stat}>
          <GitPullRequest className="size-3.5" />
          {plural(openPulls, "open pull request", "open pull requests")}
        </Link>
      )}
      {people && (
        <Link href={repoReaderPath(workspace.slug, repo, people.path)} className={stat}>
          <Users className="size-3.5" />
          {plural(people.count, "person", "people")}
        </Link>
      )}
    </div>
  );
}
