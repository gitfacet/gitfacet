// Installable Agent Skill (SKILL.md) for AI coding assistants (Claude Code, Codex, Cursor, etc.).
// Served statically at /skill.md and /.well-known/skills/gitfacet/SKILL.md, with discovery indexes
// at /.well-known/skills/index.json and /.well-known/agent-skills/index.json.

import { createHash } from "node:crypto";

export const AGENT_SKILL_NAME = "gitfacet";

export const AGENT_SKILL_DESCRIPTION =
  "Install and authenticate the GitFacet CLI (gfct), clone and push filtered Git repositories, and write or audit valid .permissions, .org/identities.yaml, and .org/groups/*.yaml access rules. Use when connecting to a GitFacet workspace, troubleshooting gfct auth or git credentials, or editing repository permissions and groups.";

export const AGENT_SKILL = `---
name: ${AGENT_SKILL_NAME}
description: ${AGENT_SKILL_DESCRIPTION}
---

# GitFacet Agent Skill

GitFacet gives every person and AI agent a filtered clone of a single Git repository: clones and history include only the folders allowed by the repository's rules on its default branch (usually \`main\`). Only the repository's default branch is served.

## 1. Installing the CLI (\`gfct\`)

Check whether \`gfct\` is already installed:

\`\`\`bash
command -v gfct || "$HOME/.local/bin/gfct" --version
\`\`\`

If missing, install it once per machine:

- **Homebrew (macOS & Linux):**
  \`\`\`bash
  brew install gitfacet/tap/gfct
  \`\`\`
- **Without Homebrew (Linux / CI / remote environments):**
  \`\`\`bash
  curl -fsSL https://gitfacet.com/install.sh | sh
  export PATH="$HOME/.local/bin:$PATH"
  \`\`\`

Verify the installation with \`gfct --version\`.

## 2. Authenticating and Connecting Git

1. Confirm the workspace gateway and repository clone URL with the user before signing in.
2. Check existing credentials first:
   \`\`\`bash
   gfct auth whoami --url <gateway-origin>
   \`\`\`
3. Sign in non-interactively so \`gfct\` stores tokens in \`~/.config/gitfacet/hosts.json\` (mode \`0600\`) and configures Git's credential helper for that gateway origin only:
   \`\`\`bash
   gfct auth login --url <repo-url> --yes
   \`\`\`
4. **Headless / SSH / remote environment fallback:** if a local loopback browser callback cannot complete, use device authorization:
   \`\`\`bash
   gfct auth login --url <repo-url> --device --no-browser --yes
   \`\`\`
   Show the printed verification URL and one-time user code to the user and wait for them to approve sign-in in their browser.

### Multiple profiles & service accounts

- Named profiles: \`gfct auth login --url <gateway> --profile <name>\`, \`gfct auth switch --url <gateway> --profile <name>\`, or \`GF_PROFILE=<name> git ...\`.
- Service accounts (CI / automation): set \`GITFACET_CLIENT_ID\` and \`GITFACET_CLIENT_SECRET\` in the environment, then run \`gfct auth login --url <gateway>\` (no browser required; the secret from \`GITFACET_CLIENT_SECRET\` is never written to disk).
- Sign out: \`gfct auth logout --url <gateway>\` (or \`--all\`).

## 3. Cloning, Verifying, and Pushing

\`\`\`bash
git clone <repo-url>
cd <repo-dir>
git status
git ls-remote origin HEAD
\`\`\`

Every push to the repository's default branch is validated server-side against \`.permissions\` and \`.org/\`:

- Changes to normal files require at least \`write\` on every modified folder.
- Changes to \`<folder>/.permissions\` require \`admin\` on that folder.
- Changes under \`.org/\` require \`admin\` in the root \`/.permissions\`.

## 4. Access Rules Format (Strict)

Rules live inside the repository itself:

- \`.org/identities.yaml\` (required): declares every user and service account.
- \`.org/groups/<name>.yaml\`: defines named groups referenced as \`"@<name>"\`.
- \`<folder>/.permissions\`: defines folder access rules (including root \`/.permissions\`).
- Nothing else may exist under \`.org/\`. File names must be exact (\`.permissions\`, lowercase).

### \`.org/identities.yaml\` (version 3)

\`\`\`yaml
version: 3
identities:
  etienne:
    sub: user_1xyz
  alice:
    iss: https://issuer.example.com   # optional
    sub: user_2abc                    # sub and/or email required
    email: alice@acme.io
  agent-ci:
    type: service                     # service account: name must start with agent-
    owner: etienne                    # optional: accountable person in this file
    sub: mch_3def                     # required: machine identity id
\`\`\`

- Usernames match \`^[a-z0-9][a-z0-9._-]*$\` and must not start with \`agent-\`.
- Service accounts start with \`agent-\`, have no email, cannot be repository admins, and are capped at \`write\`.
- Every username referenced in groups or \`grants\` must be declared in \`.org/identities.yaml\`.

### \`.org/groups/<name>.yaml\` (version 1)

\`\`\`yaml
version: 1
members: [carole, claire]    # usernames only; no nested @groups
\`\`\`

Group filenames match \`^[a-z0-9][a-z0-9-]*$\` and must not be \`all\` (\`"@all"\` is built in).

### \`<folder>/.permissions\` (version 2)

\`\`\`yaml
version: 2            # required, must be 2
inherit: true         # required below root: true adds to parent rights, false resets
grants:               # optional map of principal -> role; use {} for none
  "@dev": write
  alice: admin
  "@all": read
\`\`\`

- Allowed keys: \`version\`, \`inherit\`, \`grants\`. Any other key is rejected.
- Roles: \`read\` < \`write\` < \`admin\`. There is no deny role; use \`inherit: false\` to close a subfolder (a file with \`inherit: false\` must grant \`admin\` to at least one person).
- Evaluation walks from \`/\` down to a path's folder; \`inherit: false\` clears accumulated rights, and the strongest matching grant wins.
- Repository admins are the people granted \`admin\` in \`/.permissions\`. They can edit \`.org/\`, but cannot see inside an \`inherit: false\` folder unless granted access there.

### Strict YAML 1.2 Limits

- Single UTF-8 YAML document, at most 64 KiB (65,536 bytes), top-level map.
- No anchors (\`&\`), aliases (\`*\`), tags (\`!\`), or duplicate keys.
- Booleans must be \`true\` or \`false\` (never \`yes\`/\`no\`/\`on\`/\`off\`). Every key needs a value (\`grants: {}\`, never \`grants:\` alone).
- Rejected keys (whatever their value): \`files\`, \`push_mode\`, \`history_on_grant\`, \`owners\`.
- Per-file rules are unsupported: move a sensitive file into its own subfolder with \`inherit: false\`.

## 5. Common Recipes

- **Give a group write access:** create \`.org/groups/product.yaml\` (if missing), then set \`product/.permissions\` with \`inherit: true\` and \`"@product": write\`.
- **Make a folder private:** set \`finance/.permissions\` with \`inherit: false\` and grant \`"@finance": write\` plus at least one \`admin\`.
- **Onboard a teammate:** add them to \`.org/identities.yaml\` (requires root \`admin\`) and add them to the appropriate group or folder \`grants\`.
`;

export function agentSkillWellKnownIndex() {
  return {
    skills: [
      {
        name: AGENT_SKILL_NAME,
        description: AGENT_SKILL_DESCRIPTION,
        files: ["SKILL.md"],
      },
    ],
  };
}

export function agentSkillDiscoveryIndex() {
  const digest = createHash("sha256").update(AGENT_SKILL, "utf8").digest("hex");
  return {
    $schema: "https://schemas.agentskills.io/discovery/0.2.0/schema.json",
    skills: [
      {
        name: AGENT_SKILL_NAME,
        type: "skill-md",
        description: AGENT_SKILL_DESCRIPTION,
        url: "/.well-known/skills/gitfacet/SKILL.md",
        digest: `sha256:${digest}`,
      },
    ],
  };
}
