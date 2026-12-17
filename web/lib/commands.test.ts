import { test } from "node:test";
import assert from "node:assert/strict";
import {
  CLI_BREW_INSTALL,
  cliCurlInstall,
  repoCloneUrl,
  repoCommandsFor,
  repoConnectPlan,
  skillAddCommand,
  skillCurlCommand,
} from "./commands.ts";

const gateway = "https://git.gitfacet.com/";

test("managed clone commands never expose the upstream GitHub path", () => {
  const summary = {
    storageProvider: "managed_github" as const,
    repoSlug: "workspace",
    defaultBranch: "main",
  };
  const record = {
    ...summary,
    id: "repo-1",
    workspaceId: "ws-1",
    installationId: null,
    githubRepo: "gitfacet-repos/r-01ar3a4b5c6d7e8f9g0h1j2k3m",
    githubRepoId: 1,
    private: true,
    enabled: true,
  };
  const byo = {
    storageProvider: "byo_github" as const,
    githubRepo: "owner/repo",
    defaultBranch: "main",
  };

  assert.equal(repoCloneUrl(gateway, "acme", summary), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(repoCloneUrl(gateway, "acme", record), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(repoCloneUrl(gateway, "acme", byo), "https://git.gitfacet.com/acme/gh/owner/repo.git");
  assert.equal(repoCloneUrl(gateway, "acme", { repoSlug: "workspace" }), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(repoCloneUrl(gateway, "acme", record).includes("/gh/"), false);

  assert.deepEqual(repoCommandsFor(gateway, "acme", summary), [
    "gfct auth login --url https://git.gitfacet.com/acme/workspace.git",
    "git clone https://git.gitfacet.com/acme/workspace.git",
  ]);
});

test("repoConnectPlan builds install, login, clone, skill commands, and non-interactive agent prompt for managed and BYO repos", () => {
  const managedRecord = {
    storageProvider: "managed_github" as const,
    repoSlug: "workspace",
    githubRepo: "gitfacet-repos/r-secret-internal-name",
  };
  const managedPlan = repoConnectPlan({
    gateway,
    workspaceSlug: "acme",
    repo: managedRecord,
    appOrigin: "https://staging.gitfacet.com/",
  });

  assert.equal(managedPlan.repoName, "acme/workspace");
  assert.equal(managedPlan.gatewayOrigin, "https://git.gitfacet.com");
  assert.equal(managedPlan.appOrigin, "https://staging.gitfacet.com");
  assert.equal(managedPlan.cloneUrl, "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(managedPlan.installBrew, CLI_BREW_INSTALL);
  assert.equal(managedPlan.installScript, cliCurlInstall("https://staging.gitfacet.com"));
  assert.equal(managedPlan.installScript, "curl -fsSL https://staging.gitfacet.com/install.sh | sh");
  assert.equal(managedPlan.skillUrl, "https://staging.gitfacet.com/skill.md");
  assert.equal(managedPlan.skillCommand, skillAddCommand("https://staging.gitfacet.com"));
  assert.equal(managedPlan.skillCommand, "npx skills add https://staging.gitfacet.com");
  assert.equal(managedPlan.skillCurlCommand, skillCurlCommand("https://staging.gitfacet.com"));
  assert.equal(
    managedPlan.skillCurlCommand,
    "mkdir -p ~/.agents/skills/gitfacet && curl -fsSL https://staging.gitfacet.com/skill.md -o ~/.agents/skills/gitfacet/SKILL.md",
  );
  assert.equal(managedPlan.loginCommand, "gfct auth login --url https://git.gitfacet.com/acme/workspace.git");
  assert.equal(managedPlan.cloneCommand, "git clone https://git.gitfacet.com/acme/workspace.git");

  assert.ok(managedPlan.agentPrompt.includes(CLI_BREW_INSTALL));
  assert.ok(managedPlan.agentPrompt.includes("https://staging.gitfacet.com/install.sh | sh"));
  assert.ok(managedPlan.agentPrompt.includes("npx skills add https://staging.gitfacet.com"));
  assert.ok(managedPlan.agentPrompt.includes("https://staging.gitfacet.com/skill.md"));
  assert.ok(managedPlan.agentPrompt.includes("gfct auth whoami --url https://git.gitfacet.com"));
  assert.ok(managedPlan.agentPrompt.includes("gfct auth login --url https://git.gitfacet.com/acme/workspace.git --yes"));
  assert.ok(managedPlan.agentPrompt.includes("gfct auth login --url https://git.gitfacet.com/acme/workspace.git --device --no-browser --yes"));
  assert.ok(managedPlan.agentPrompt.includes("git clone https://git.gitfacet.com/acme/workspace.git"));
  assert.ok(managedPlan.agentPrompt.includes("https://staging.gitfacet.com/llms.txt"));
  assert.equal(managedPlan.agentPrompt.includes("r-secret-internal-name"), false);
  assert.equal(JSON.stringify(managedPlan).includes("r-secret-internal-name"), false);

  const byoPlan = repoConnectPlan({
    gateway: "https://git.acme.test",
    workspaceSlug: "acme",
    repo: { storageProvider: "byo_github", githubRepo: "acme-inc/brain" },
  });
  assert.equal(byoPlan.repoName, "acme/gh/acme-inc/brain");
  assert.equal(byoPlan.cloneUrl, "https://git.acme.test/acme/gh/acme-inc/brain.git");
  assert.equal(byoPlan.appOrigin, "https://gitfacet.com");
  assert.equal(byoPlan.skillUrl, "https://gitfacet.com/skill.md");
  assert.equal(byoPlan.skillCommand, "npx skills add https://gitfacet.com");
  assert.ok(byoPlan.agentPrompt.includes("https://gitfacet.com/install.sh | sh"));
  assert.ok(byoPlan.agentPrompt.includes("https://gitfacet.com/skill.md"));
  assert.ok(byoPlan.agentPrompt.includes("https://gitfacet.com/llms.txt"));
});
