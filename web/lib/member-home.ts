// Where a workspace member lands: the reader of a repository they can read, and which
// repositories the reader's switcher offers them. "Can read" comes from each repository's
// `.permissions` (the caller's own rights), never from the workspace role.
import type { RepoRecord } from "./store.ts";

export type MemberWorkspaceState =
  | { kind: "redirect"; repo: RepoRecord }
  | { kind: "setup_pending" }
  | { kind: "no_access" };

/** Classifies the landing state for a non-admin workspace member. */
export function classifyMemberWorkspaceState(
  repos: readonly RepoRecord[],
  readable: readonly RepoRecord[],
): MemberWorkspaceState {
  if (readable.length > 0) return { kind: "redirect", repo: readable[0] };

  if (repos.some((r) => r.enabled && (r.storageProvider !== "managed_github" || r.provisioningState === "ready"))) {
    return { kind: "no_access" };
  }

  if (
    repos.length === 0 ||
    repos.some((r) => r.storageProvider === "managed_github" && r.provisioningState !== "ready")
  ) {
    return { kind: "setup_pending" };
  }

  return { kind: "no_access" };
}

/**
 * The enabled repositories in which `canRead` finds something the caller may read, sorted by
 * name. A repository whose rights can't be resolved (GitHub down, empty repo) is left out.
 */
export async function readableRepos(
  records: readonly RepoRecord[],
  canRead: (record: RepoRecord) => Promise<boolean>,
): Promise<RepoRecord[]> {
  const enabled = records.filter((r) => r.enabled).sort((a, b) => a.githubRepo.localeCompare(b.githubRepo));
  const ok = await Promise.all(enabled.map((r) => canRead(r).catch(() => false)));
  return enabled.filter((_, i) => ok[i]);
}
