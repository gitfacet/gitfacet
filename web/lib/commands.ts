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

export function repoCommandsFor(gateway: string, workspaceSlug: string, repo: RepoCommandInput): string[] {
  const url = repoCloneUrl(gateway, workspaceSlug, repo);
  return [`gfct auth login --url ${url}`, `git clone ${url}`];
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

/** Full CLI install, OIDC sign-in, clone commands, Agent Skill commands, and AI agent onboarding prompt for a repository. */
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
    `Connect my machine to the GitFacet repository ${repoName} and make standard git commands work:`,
    ``,
    `1. Install the GitFacet CLI (gfct) if it is not already installed:`,
    `   - Check \`command -v gfct\` (or \`$HOME/.local/bin/gfct\`).`,
    `   - If missing and \`brew\` is available, run: \`${installBrew}\``,
    `   - Otherwise, install via: \`${installScript}\` and add \`$HOME/.local/bin\` to \`PATH\`.`,
    `   - Verify with \`gfct --version\`.`,
    ``,
    `2. Sign in to the GitFacet gateway (${gatewayOrigin}):`,
    `   - Check \`gfct auth whoami --url ${gatewayOrigin}\`.`,
    `   - If not signed in (or token is expired without refresh), run: \`${loginCommand} --yes\``,
    `   - If a local browser callback cannot complete (for example in a remote session or container), run: \`${loginCommand} --device --no-browser --yes\`, print the verification URL and one-time code for me to approve, and wait for sign-in to complete.`,
    ``,
    `3. Clone and verify Git access:`,
    `   - Run \`${cloneCommand}\` (or \`git pull\` if the repository is already cloned here).`,
    `   - Inside the cloned folder, run \`git status\` and \`git ls-remote origin HEAD\` to confirm Git works without password prompts.`,
    ``,
    `4. Inspect the repository:`,
    `   - List the visible folders and summarize what is in the repository (including \`.permissions\` and \`.org/identities.yaml\` if present).`,
    `   - For durable GitFacet rules and CLI guidance, install the GitFacet skill (\`${skillCommand}\`) or read ${skillUrl} (and ${normalizedApp}/llms.txt) before creating or editing any \`.permissions\` or \`.org/\` files.`,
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
