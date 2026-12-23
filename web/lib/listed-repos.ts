// The repositories a workspace shows, and where the top navigation leads.
import type { RepoRecord } from "./store.ts";
import { isManagedRepo, repoReaderPath } from "./workspace-paths.ts";

/** A managed repository whose storage isn't ready yet. */
export const settingUp = (r: RepoRecord) => isManagedRepo(r) && !!r.provisioningState && r.provisioningState !== "ready";

/** What the workspace page lists: served repositories, plus managed ones still being set up. */
export const listedRepos = (repos: readonly RepoRecord[]) => repos.filter((r) => r.enabled || settingUp(r));

/**
 * The first link of the top navigation: the repository itself when the workspace has only one.
 * A member always gets the same link, to `/`, which opens a repository they can read: neither its
 * name nor its label says anything about repositories they can't.
 */
export function repositoryLink(workspaceSlug: string, repos: readonly RepoRecord[], admin: boolean): { label: string; href: string } {
  if (!admin) return { label: "Repository", href: "/" };
  const listed = listedRepos(repos);
  if (listed.length !== 1) return { label: "Repositories", href: "/" };
  return { label: "Repository", href: !settingUp(listed[0]) ? repoReaderPath(workspaceSlug, listed[0]) : "/" };
}
