// The numbers next to a repository on the workspace page. Both are counted with the caller's own
// rights: the workspace role never widens them, and what is hidden looks the same as what is absent.
import { IDENTITIES_PATH, USERS_PATH } from "./identities.ts";
import type { TeamDirectory } from "./team-directory.ts";

export type RepoStats = {
  /** Open pull requests the caller can read; 0 also when some exist that they can't. */
  openPulls: number;
  /** People in the repository's directory, and its file; `null` when the caller can't read it. */
  people: { count: number; path: string } | null;
};

export type RepoStatsDeps = {
  /** How many open pull requests the caller can read. */
  countReadablePulls(): Promise<number>;
  /** The repository's directory, read with the caller's rights. */
  directory(): Promise<TeamDirectory>;
  onError?(what: "pulls" | "people", error: Error): void;
};

/** A number that can't be loaded is left out: it must not break the list of repositories. */
export async function repoStats(deps: RepoStatsDeps): Promise<RepoStats> {
  const dir = await deps.directory().catch((error: Error) => {
    deps.onError?.("people", error);
    return null;
  });
  const people =
    dir?.kind === "ok"
      ? { count: dir.identities.filter((i) => i.type !== "service").length, path: dir.legacy ? USERS_PATH : IDENTITIES_PATH }
      : null;
  // Someone who isn't in the repository can read no pull request: don't even ask. Whether to ask
  // depends only on the caller, never on what exists: the response time would give that away.
  if (dir?.kind === "unlisted") return { openPulls: 0, people };
  const openPulls = await deps.countReadablePulls().catch((error: Error) => {
    deps.onError?.("pulls", error);
    return 0;
  });
  return { openPulls, people };
}
