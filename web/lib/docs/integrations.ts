/** Shared public integration catalog used by the marketing page and agent-readable documentation. */

import { LLM_GUIDE } from "./llm-guide.ts";

export const AGENT_BOUNDARIES = {
  autonomous: [
    "Install gfct from /install.sh.",
    "Authenticate with pre-provisioned machine credentials (GITFACET_CLIENT_ID / GITFACET_CLIENT_SECRET via /api/oauth/token).",
    "Clone, pull, and push facets over Git Smart HTTP.",
    "Read public docs at /llms.txt, /llms-full.txt, /docs.md, and /skill.md.",
    "Read and search through MCP after a human OAuth flow using a user_* identity.",
  ],
  human: [
    "Create a workspace and complete onboarding.",
    "Connect a GitHub App or a bring-your-own GitHub account.",
    "Approve a device flow at /device.",
    "Create or rotate agent-* service accounts and mch_* secrets.",
    "Invite members.",
    "Configure outbound GitHub backups or sync targets.",
  ],
  unsupported: [
    "Admin CLI or API operations with machine tokens. mch_* is capped at write and never receives admin.",
    "MCP write tools or MCP authentication with machine tokens.",
    "Non-main branches.",
    "Native bidirectional Cloudflare Artifacts sync.",
  ],
} as const;

export type IntegrationStatus = "Supported today" | "Read-only" | "In progress / Manual today" | "Human setup";

export type Integration = {
  slug: string;
  name: string;
  status: IntegrationStatus;
  summary: string;
  works: readonly string[];
  caveats: readonly string[];
  prompt: string;
};

export const INTEGRATIONS: readonly Integration[] = [
  {
    slug: "coding-agents",
    name: "Claude Code, Codex & Cursor",
    status: "Supported today",
    summary: "Use gfct and the GitFacet Agent Skill to give a coding agent an ACL-scoped, ordinary Git clone.",
    works: [
      "Fetch /skill.md, install gfct from /install.sh, and use OAuth device login or pre-provisioned machine credentials.",
      "Clone, pull, and push the visible facet over Git Smart HTTP on the main branch.",
      "Verify the paths visible to the agent before it edits anything.",
    ],
    caveats: [
      "Device approval happens in a browser at /device.",
      "Creating or rotating an agent-* service account and its mch_* secret happens in the workspace browser UI.",
      "The agent receives only the paths granted to its identity. It cannot self-escalate to admin.",
    ],
    prompt: `Set up GitFacet for this coding agent. Fetch https://gitfacet.com/skill.md, install gfct with curl -fsSL https://gitfacet.com/install.sh | sh, then authenticate to [GITFACET_GATEWAY_URL] using the pre-provisioned GITFACET_CLIENT_ID and GITFACET_CLIENT_SECRET if they are available. Otherwise start gfct auth login --device --no-browser and show me the verification URL and one-time code so I can approve it in a browser. Clone [REPO_URL] with git clone --depth=1, inspect git status and git ls-tree -r --name-only HEAD, and report which paths are visible. Creating or rotating an agent-* identity and its mch_* secret requires a human in the browser.`,
  },
  {
    slug: "cloudflare-artifacts",
    name: "Cloudflare Artifacts + Kumo UI",
    status: "In progress / Manual today",
    summary: "Use an outbound V1 sync to expose a filtered GitFacet snapshot through the native Cloudflare Artifacts repository browser and Kumo UI.",
    works: [
      "Bind a Cloudflare Artifacts repository to a GitFacet agent-* identity. GitFacet pushes the agent's filtered facet to Artifacts.",
      "Use env.ARTIFACTS Worker bindings, ArtifactFS, and the native @cloudflare/artifacts Kumo repository browser with zero custom SDK adapter.",
      "An agent can clone its ACL-scoped facet with gfct, push an ephemeral filtered snapshot, and wire the native Artifacts UI.",
    ],
    caveats: [
      "Cloudflare Artifacts tokens are repo-wide. They do not guarantee git push --force or orphan SHA-1 garbage collection, so a permanent naive mirror can preserve access after ACL revocation. Rotate the repository and revoke its tokens whenever ACL access is revoked.",
      "Cloudflare limits are 64 MiB per push, 50,000 objects, and 32 MiB per file.",
      "Bidirectional sync through cf.artifacts.repo.pushed Queue into GitFacet replay is V2 and is not supported today.",
    ],
    prompt: `Today, create or target an ephemeral Cloudflare Artifacts repository [CF_NAMESPACE]/[CF_REPO] with a short-lived write token. Clone the ACL-scoped GitFacet facet from [GITFACET_REPO_URL] with gfct and Bearer credentials, push only that filtered snapshot to the Artifacts repository, and wire @cloudflare/artifacts with the native Kumo UI using the env.ARTIFACTS Worker binding and ArtifactFS. Add a guardrail that rotates the Artifacts repository and revokes its repo-wide tokens whenever GitFacet ACL access is revoked. Do not promise force-push support or orphan SHA-1 garbage collection. Keep the cf.artifacts.repo.pushed Queue -> GitFacet replay loop out of this V1 setup because bidirectional sync is V2.`,
  },
  {
    slug: "artifactfs",
    name: "ArtifactFS",
    status: "Supported today",
    summary: "Fast blobless sandbox clones work directly against GitFacet because every facet is standard Git.",
    works: [
      "Configure ArtifactFS with the GitFacet Smart HTTP repository URL.",
      "Use gfct to install credentials or provide a short-lived Bearer credential for [GITFACET_REPO_URL].",
      "Keep sandbox reads bounded by the same folder ACLs as the facet.",
    ],
    caveats: [
      "ArtifactFS does not widen GitFacet permissions. A sandbox sees only the identity's filtered facet.",
      "Use an agent-* identity for unattended sandboxes and rotate its secret through the human-controlled workspace UI.",
    ],
    prompt: `Configure ArtifactFS for [GITFACET_REPO_URL]. Install or locate gfct, authenticate with the pre-provisioned machine credentials when available, and pass the resulting short-lived Bearer credential to ArtifactFS. Clone the facet as a blobless or fast sandbox clone, run a path listing to verify that hidden folders are absent, and keep the repository on main. If credentials are missing, stop and ask a human to provision an agent-* identity in the browser.`,
  },
  {
    slug: "mcp-connector",
    name: "MCP Connector",
    status: "Read-only",
    summary: "Claude, ChatGPT, IDEs, and other MCP clients can search the current filtered workspace view.",
    works: [
      "Connect to /[WORKSPACE]/mcp with list_repositories, search, fetch, and list_files tools.",
      "Use user_* OAuth identities so every call is checked against the member's current workspace and repository permissions.",
      "Read the latest main content without cloning a local repository.",
    ],
    caveats: [
      "MCP accepts user_* OAuth only. mch_* machine tokens are not accepted for MCP authentication.",
      "The connector is read-only. It has no write tools and does not expose commit history.",
    ],
    prompt: `Register the GitFacet MCP server at https://gitfacet.com/[WORKSPACE]/mcp in this MCP client. Complete the user OAuth flow in the browser, then call list_repositories, list_files for one repository, search for a known term, and fetch one result. Confirm that the server is read-only, uses a user_* identity, returns only the current main view, and does not accept mch_* machine tokens or expose commit history.`,
  },
  {
    slug: "headless-ci",
    name: "Headless CI/CD & service accounts",
    status: "Supported today",
    summary: "GitHub Actions and other CI jobs can clone and push a scoped facet with OAuth client credentials.",
    works: [
      "Exchange GITFACET_CLIENT_ID and GITFACET_CLIENT_SECRET at /api/oauth/token for short-lived machine tokens.",
      "Run standard git clone, pull, and push operations through gfct and Git Smart HTTP.",
      "Scope each job to an agent-* identity declared in .org/identities.yaml and granted write access to specific folders.",
    ],
    caveats: [
      "Machine identities use the mch_* subject and are capped at the write role. They cannot administer .permissions, manage members, or call control-plane APIs.",
      "Creating identities and secrets is a human setup step. Store secrets only in the CI secret store and never write them to disk.",
      "Only main is supported. Branch creation, tags, and force pushes are refused.",
    ],
    prompt: `Set up a CI job for [GITFACET_REPO_URL]. Store GITFACET_CLIENT_ID and GITFACET_CLIENT_SECRET in the CI secret store, install gfct from https://gitfacet.com/install.sh, run gfct auth login --url [GITFACET_GATEWAY_URL], then git clone --depth=1 [GITFACET_REPO_URL], make only the permitted changes, and git push origin main. Check gfct auth whoami before the job and report the visible paths. Do not attempt admin operations, branch creation, tags, force pushes, or MCP with the mch_* token. If the agent-* identity or secret does not exist, ask a human to create it in the browser.`,
  },
  {
    slug: "github-backup",
    name: "GitHub outbound backup",
    status: "Human setup",
    summary: "Workspace Settings can mirror a complete main branch to a private GitHub backup repository.",
    works: [
      "Configure an outbound backup destination in workspace Settings.",
      "Back up the entire main branch, including .permissions and hidden files, to a private GitHub repository.",
      "Audit the destination and its GitHub credentials before enabling the backup.",
    ],
    caveats: [
      "This is a full-repository mirror, not an ACL-filtered facet. Every backup reader can receive .permissions, .org, and hidden files.",
      "A human must connect GitHub and configure the destination in workspace Settings. Agents cannot create or rotate that connection autonomously.",
    ],
    prompt: `Audit the GitFacet backup posture for [WORKSPACE]. Identify whether an outbound GitHub backup is enabled, confirm that its destination is private, and prepare [GITHUB_OWNER]/[GITHUB_REPO] as the destination after a human connects GitHub in workspace Settings. Explain that this backup mirrors the entire main branch, including .permissions and hidden files, and is not an ACL-filtered facet. Do not enable the connection or send anything externally without a human approving the browser setup.`,
  },
] as const;

export function integrationCatalogMarkdown(): string {
  return INTEGRATIONS.map((integration) => {
    const works = integration.works.map((item) => `- ${item}`).join("\n");
    const caveats = integration.caveats.map((item) => `- ${item}`).join("\n");
    return `## ${integration.name}\n\n**Status:** ${integration.status}\n\n${integration.summary}\n\n### Works today\n\n${works}\n\n### Not supported and security caveats\n\n${caveats}\n\n### Copyable setup prompt\n\n\`\`\`text\n${integration.prompt}\n\`\`\`\n`;
  }).join("\n");
}

export function agentBoundariesMarkdown(): string {
  const section = (title: string, values: readonly string[]) => `### ${title}\n\n${values.map((item) => `- ${item}`).join("\n")}`;
  return [
    "## Agent capability and boundaries",
    "",
    "GitFacet separates data-plane operations an agent can perform with an existing identity from control-plane actions that still require a human browser session.",
    "",
    section("Autonomous today", AGENT_BOUNDARIES.autonomous),
    "",
    section("Requires human approval or a browser session today", AGENT_BOUNDARIES.human),
    "",
    section("Not supported yet", AGENT_BOUNDARIES.unsupported),
  ].join("\n");
}

export function docsMarkdown(): string {
  return [
    "# GitFacet agent and integration reference",
    "",
    "GitFacet is a standard Git server where each facet is filtered by folder permissions. This reference combines the permissions language, agent boundaries, and integration setup details.",
    "",
    agentBoundariesMarkdown(),
    "",
    "## Public machine-readable documentation",
    "",
    "- `/llms.txt` is the concise permissions and workflow guide.",
    "- `/llms-full.txt` combines this reference, the concise guide, and all integration prompts.",
    "- `/skill.md` and `/.well-known/skills/gitfacet/SKILL.md` are the installable Agent Skill.",
    "",
    "## Permissions and Git workflow",
    "",
    LLM_GUIDE,
    "",
    "## Integrations",
    "",
    integrationCatalogMarkdown(),
    "## Source pages",
    "",
    "- `/docs` contains the visual permissions reference.",
    "- `/integrations` contains the visual integration catalog.",
  ].join("\n");
}
