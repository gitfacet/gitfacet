import { isManagedRepo, managedRepoName, replicaName } from "./workspace-paths.ts";

type RepoCommandInput = {
  storageProvider?: "byo_github" | "managed_github";
  repoSlug?: string | null;
  githubRepo?: string;
};

export const CLI_BREW_INSTALL = "brew install gitfacet/tap/gfct";

export function cliCurlInstall(appOrigin = "https://gitfacet.com"): string {
  return `curl -fsSL ${appOrigin.replace(/\/+$/, "")}/install.sh | sh`;
}

export function skillAddCommand(appOrigin = "https://gitfacet.com"): string {
  return `npx skills add ${appOrigin.replace(/\/+$/, "")}`;
}

export function skillCurlCommand(appOrigin = "https://gitfacet.com"): string {
  return `mkdir -p ~/.agents/skills/gitfacet && curl -fsSL ${appOrigin.replace(/\/+$/, "")}/skill.md -o ~/.agents/skills/gitfacet/SKILL.md`;
}

export function repoOrigin(gateway: string): string {
  return gateway.replace(/\/+$/, "");
}

function usesManagedPath(repo: RepoCommandInput): boolean {
  return (
    isManagedRepo({ ...repo, githubRepo: repo.githubRepo ?? "" }) ||
    (!repo.githubRepo && !!repo.repoSlug)
  );
}

/**
 * The two commands to copy for an exposed repository (§4.6). The origin comes from GITACL_PUBLIC_URL.
 * The clone URL names the replica: `<gateway>/<workspace>/gh/<owner>/<repo>.git`.
 */
export function repoCommands(gateway: string, workspaceSlug: string, fullName: string): string[] {
  const url = `${repoOrigin(gateway)}/${replicaName(workspaceSlug, fullName)}.git`;
  return [`gfct auth login --url ${url}`, `git clone ${url}`];
}

export function repoCloneUrl(gateway: string, workspaceSlug: string, repo: RepoCommandInput): string {
  const origin = repoOrigin(gateway);
  const name = usesManagedPath(repo)
    ? managedRepoName(workspaceSlug, repo.repoSlug ?? "workspace")
    : replicaName(workspaceSlug, repo.githubRepo ?? "");
  return `${origin}/${name}.git`;
}

export type RepoConnectPlan = {
  repoName: string;
  cloneUrl: string;
  gatewayOrigin: string;
  appOrigin: string;
  installBrew: string;
  installScript: string;
  skillUrl: string;
  skillCommand: string;
  skillCurlCommand: string;
  loginCommand: string;
  cloneCommand: string;
  agentPrompt: string;
};

/** Full CLI install, OIDC sign-in, clone commands, Agent Skill commands, and coding agent setup prompt for a repository. */
export function repoConnectPlan({
  gateway,
  workspaceSlug,
  repo,
  appOrigin = "https://gitfacet.com",
}: {
  gateway: string;
  workspaceSlug: string;
  repo: RepoCommandInput;
  appOrigin?: string;
}): RepoConnectPlan {
  const gatewayOrigin = repoOrigin(gateway);
  const normalizedApp = appOrigin.replace(/\/+$/, "");
  const cloneUrl = repoCloneUrl(gatewayOrigin, workspaceSlug, repo);
  const repoName = usesManagedPath(repo)
    ? managedRepoName(workspaceSlug, repo.repoSlug ?? "workspace")
    : replicaName(workspaceSlug, repo.githubRepo ?? "");
  const installBrew = CLI_BREW_INSTALL;
  const installScript = cliCurlInstall(normalizedApp);
  const skillUrl = `${normalizedApp}/skill.md`;
  const skillCommand = skillAddCommand(normalizedApp);
  const skillCurl = skillCurlCommand(normalizedApp);
  const loginCommand = `gfct auth login --url ${cloneUrl}`;
  const cloneCommand = `git clone ${cloneUrl}`;

  const agentPrompt = [
    `Connect this machine to my GitFacet repository ${repoName}.`,
    ``,
    `If you are a chat app (Claude, ChatGPT or similar) rather than a coding agent (Claude Code, Codex, Cursor or similar), stop here, even if you can run code. Tell me to paste this prompt into a coding agent instead: a chat app doesn't have the permissions this setup needs.`,
    ``,
    `1. If \`gfct\` is missing, install it with \`${installBrew}\`. Without Homebrew, use \`${installScript}\` and add \`$HOME/.local/bin\` to \`PATH\`.`,
    `2. Run \`gfct auth whoami --url ${gatewayOrigin}\`. If I'm not signed in, run \`${loginCommand} --yes\`. If no browser can open here, add \`--device --no-browser\`, show me the link and code, and wait for me to approve.`,
    `3. Run \`${cloneCommand}\`, or \`git pull\` if it is already cloned. In the clone, check that \`git ls-remote origin HEAD\` works without a password.`,
    `4. Tell me which folders I can see.`,
  ].join("\n");

  return {
    repoName,
    cloneUrl,
    gatewayOrigin,
    appOrigin: normalizedApp,
    installBrew,
    installScript,
    skillUrl,
    skillCommand,
    skillCurlCommand: skillCurl,
    loginCommand,
    cloneCommand,
    agentPrompt,
  };
}
