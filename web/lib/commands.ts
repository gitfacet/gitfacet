import { isManagedRepo, replicaName } from "./workspace-paths.ts";

type RepoCommandInput = {
  storageProvider?: "byo_github" | "managed_github";
  repoSlug?: string | null;
  githubRepo?: string;
  defaultBranch?: string;
};

/**
 * The two commands to copy for an exposed repository (§4.6). The origin comes from GITACL_PUBLIC_URL.
 * The clone URL names the replica: `<gateway>/<workspace>/gh/<owner>/<repo>.git`.
 */
export function repoCommands(gateway: string, workspaceSlug: string, fullName: string): string[] {
  const url = `${gateway.replace(/\/+$/, "")}/${replicaName(workspaceSlug, fullName)}.git`;
  return [`gfct auth login --url ${url}`, `git clone ${url}`];
}

export function repoCloneUrl(gateway: string, workspaceSlug: string, repo: RepoCommandInput): string {
  const origin = gateway.replace(/\/+$/, "");
  const managed =
    isManagedRepo({ ...repo, githubRepo: repo.githubRepo ?? "" }) ||
    (!repo.githubRepo && !!repo.repoSlug);
  const name = managed
    ? `${workspaceSlug}/${repo.repoSlug ?? "workspace"}`
    : replicaName(workspaceSlug, repo.githubRepo ?? "");
  return `${origin}/${name}.git`;
}

export function repoCommandsFor(gateway: string, workspaceSlug: string, repo: RepoCommandInput): string[] {
  const url = repoCloneUrl(gateway, workspaceSlug, repo);
  return [`gfct auth login --url ${url}`, `git clone ${url}`];
}

export function existingRepoCommands(gateway: string, workspaceSlug: string, repo: RepoCommandInput): string[] {
  const url = repoCloneUrl(gateway, workspaceSlug, repo);
  const branch = repo.defaultBranch || "main";
  return [
    `gfct auth login --url ${url}`,
    `git remote set-url origin ${url}`,
    `git pull origin ${branch} --allow-unrelated-histories`,
    `git push -u origin ${branch}`,
  ];
}
