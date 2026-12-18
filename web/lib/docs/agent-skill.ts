// Installable Agent Skill (SKILL.md) for AI coding assistants (Claude Code, Codex, Cursor, etc.).
// Served statically at /skill.md and /.well-known/skills/gitfacet/SKILL.md, with discovery indexes
// at /.well-known/skills/index.json and /.well-known/agent-skills/index.json.

import { createHash } from "node:crypto";

export const AGENT_SKILL_NAME = "gitfacet";

export const AGENT_SKILL_DESCRIPTION =
  "Install and authenticate the GitFacet CLI (gfct), clone and sync filtered Git repositories (--depth=1 on main), move files across permission boundaries, recover from history rewrites, troubleshoot git-acl push refusals, and write or audit valid .permissions, .org/identities.yaml, and .org/groups/*.yaml access rules. Use when connecting to a GitFacet workspace, troubleshooting gfct auth, git credentials, or push errors, or editing repository permissions and groups.";

export const AGENT_SKILL = `---
name: ${AGENT_SKILL_NAME}
description: ${AGENT_SKILL_DESCRIPTION}
---

# GitFacet Agent Skill

GitFacet gives every person and AI agent a filtered clone of a single Git repository: clones and history include only the folders allowed by the repository's rules on its default branch (\`main\`). Only the default branch is served and writable.

> To install or update this skill on another machine: \`npx skills add https://gitfacet.com\` (also served directly at \`https://gitfacet.com/skill.md\` and \`https://gitfacet.com/.well-known/skills/gitfacet/SKILL.md\`).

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
3. **Human sign-in (OAuth only — never passwords):** sign in non-interactively so \`gfct\` stores tokens in \`~/.config/gitfacet/hosts.json\` (mode \`0600\`) and configures Git for that gateway origin only:
   \`\`\`bash
   gfct auth login --url https://git.gitfacet.com --yes
   \`\`\`
4. **Headless / SSH / remote environment fallback:** if a local loopback browser callback cannot complete, use RFC 8628 device authorization:
   \`\`\`bash
   gfct auth login --url https://git.gitfacet.com --device --no-browser --yes
   \`\`\`
   Show the printed verification URL and one-time user code to the user and wait for them to approve sign-in in their browser.

### Autonomous agents & CI (service accounts)

Autonomous agents and CI jobs authenticate as a service account (\`agent-*\` declared in \`.org/identities.yaml\`) using client credentials — no browser required:

\`\`\`bash
export GITFACET_CLIENT_ID="gfc_..."
export GITFACET_CLIENT_SECRET="..."   # from your secret store; never written to disk
gfct auth login --url https://git.gitfacet.com
\`\`\`

Short-lived machine tokens (at most 1 hour) renew automatically through \`gfct\` when under 2 minutes remain.

### Multiple profiles

- Inspect stored profiles and the active identity: \`gfct auth whoami\` (add \`--url <gateway>\` or \`--json\` for scripts).
- Sign in under a named profile: \`gfct auth login --url https://git.gitfacet.com --profile <name>\`.
- Switch active profile: \`gfct auth switch --url https://git.gitfacet.com --profile <name>\` (or \`gfct auth switch --profile <name>\` when one gateway is configured).
- Override for a single command without switching: \`GF_PROFILE=<name> git ...\`. (An unknown profile name fails closed and returns no credentials.)
- Sign out: \`gfct auth logout --url https://git.gitfacet.com\` (or \`--profile <name>\`, or \`--all\`).

### Domain-scoped Git configuration

Unless \`--skip-git-config\` is passed, \`gfct auth login\` automatically writes two origin-scoped entries in \`~/.gitconfig\`:

1. A Git credential helper bound strictly to that gateway origin (\`[credential "<origin>"]\`).
2. \`pull.rebase = true\` and \`rebase.autoStash = true\` scoped **only** to that gateway origin via Git's \`includeIf "hasconfig:remote.*.url:<origin>/**"\`, so GitHub and other Git remotes are unaffected.

On Git < 2.36 (which predates \`hasconfig:remote.*.url\`) or when using \`--skip-git-config\`, configure each cloned repository manually:

\`\`\`bash
git config pull.rebase true
git config rebase.autoStash true
\`\`\`

## 3. Recommended Clone and Sync Workflow (\`--depth=1\` on \`main\`)

GitFacet repositories operate on a single branch (\`main\`). Use **shallow clones by default** for faster clones and minimal local disk usage, especially on large repositories:

\`\`\`bash
git clone --depth=1 https://git.gitfacet.com/<org>/<repo>.git
cd <repo>
git status
git ls-remote origin HEAD
\`\`\`

- Shallow clones support fast-forward pushes and syncing with \`git pull --rebase --depth=1\`.
- Always push linear commits directly to \`main\` (\`git push origin main\`). Non-default branches, tags, branch creation/deletion, and force pushes are refused.

Every push to \`main\` is validated server-side against \`.permissions\` and \`.org/\`:

- Changes to normal files require at least \`write\` on every modified folder.
- Changes to \`<folder>/.permissions\` require \`admin\` on that folder.
- Changes under \`.org/\` require \`admin\` in the root \`/.permissions\`.

## 4. Moving and Deleting Files Across Permission Boundaries

Every commit's modified paths must share the **exact same set of readers** (computed in the permissions state produced by that commit), so commit messages cannot leak across audiences. Only two exceptions exist: an exact-rename-only narrowing move (below), or a repository-admin commit that modifies only \`.org/**\` and \`**/.permissions\`.

- **Delete or move within the same permission scope (same readers):** use a normal fast-forward commit (\`git rm\` or \`git mv\`). Deleting all visible files in a folder never touches hidden subfolders inside it.
- **Private / narrower folder → broader / shared folder (2 commits):** a single-commit \`git mv\` is refused with \`different-readers\` because the destination's readers are not a subset of the source's readers. Use two commits:
  1. **Commit 1 — copy to the destination:** \`cp <src> <dst> && git add <dst> && git commit -m "..."\`
     *(Note: creating this copy intentionally shares the file's content with everyone who can read the broader destination folder.)*
  2. **Commit 2 — delete the source:** \`git rm <src> && git commit -m "..."\`
- **Shared / broader folder → private / narrower folder (single-commit exact \`git mv\`):**
  \`\`\`bash
  git mv <src> <dst>
  git commit -m "Move <file> to private folder"
  \`\`\`
  - The commit must contain **only exact renames** (unchanged content, no other file edits or unrelated paths in the same commit). If moving multiple files in one commit, all destinations must have the same readers, and every destination's readers must be a subset of its source's readers. If you also need to edit the file, commit the edit in a **following** commit.
  - **Retroactive history protection:** an exact narrowing \`git mv\` intentionally rewrites visible history for readers who lose access, removing the moved file from all past commits in their view (while readers of the destination keep its full \`git log --follow\` history). Using a 2-commit copy+delete instead does *not* hide earlier versions at the old path.

## 5. Recovering from History Rewrites (and Pitfalls to Avoid)

Because commit SHAs are computed from each user's filtered tree, revoking access, closing a folder (\`inherit: false\`), or performing an exact narrowing \`git mv\` rewrites visible history for affected readers (\`origin/main\` receives a \`forced update\` with new commit SHAs).

### Safe realignment commands

- **Normal sync (with or without local commits):**
  \`\`\`bash
  git pull --rebase              # or: git pull --rebase --depth=1 (shallow clone)
  \`\`\`
  With \`gfct\`'s domain-scoped \`pull.rebase = true\` and \`rebase.autoStash = true\`, plain \`git pull\` runs the same rebase automatically.
- **No local commits:** \`git fetch && git reset --hard origin/main\` realigns immediately.

### Pitfalls to avoid

- **NEVER run \`git pull --no-rebase\`:** it attempts a merge (creating a merge commit or failing with unrelated histories), and pushes with merge commits are always rejected with \`merge: redo your work with git pull --rebase\`.
- **NEVER run bare \`git rebase origin/main\` without \`--fork-point\`** after a history rewrite: without \`--fork-point\`, Git can replay pre-rewrite or masked commits onto the new tip, causing spurious conflicts or \`unauthorized\` push refusals. \`git pull --rebase\` uses \`--fork-point\` automatically (or explicitly run \`git rebase --fork-point origin/main\`).

### Resolving \`DU\` (modify/delete) conflicts during rebase

If a file you edited locally was moved into a private folder or hidden from your view upstream, \`git pull --rebase\` stops with a \`DU\` (modify/delete) conflict:

1. Run \`git status\` to identify the \`DU <path>\` file.
2. Accept removal with \`git rm <path>\` (if you need to keep your edits, copy them into an allowed folder first, then \`git rm <path>\`).
3. Continue with \`git rebase --continue\`.
4. If a local commit mixed visible files and a newly hidden folder and rebase becomes tangled, recover cleanly with:
   \`\`\`bash
   git rebase --abort
   git format-patch --binary -1 -o /tmp/gf-patch
   git reset --hard origin/main
   git apply --index --exclude='<hidden-folder>/*' /tmp/gf-patch/*.patch
   git commit -m "Reapply visible changes"
   \`\`\`

### Optional local disk purge

History rewrites cannot delete objects already downloaded to your local \`.git/objects\` (kept reachable by Git's reflog). To evict unreachable old objects immediately after realigning:

\`\`\`bash
git reflog expire --expire=now --all && git gc --prune=now
\`\`\`

Or start fresh with \`git clone --depth=1 https://git.gitfacet.com/<org>/<repo>.git\`.

## 6. Troubleshooting \`git-acl\` Push Refusals and HTTP Errors

Push refusals print lines of the form \`remote: git-acl: denied: <path>: <code>: <explanation>\`. All pushes are all-or-nothing: if any commit fails a check, nothing is written upstream.

| Error / Code | Cause | Agent recovery |
| --- | --- | --- |
| \`unauthorized\` | Missing \`write\` on the path (\`admin\` for \`.permissions\`, root \`admin\` for \`.org/\`), collision with a hidden path, or case/Unicode variant of an existing upstream path. | Verify active identity (\`gfct auth whoami\` / \`GF_PROFILE\`), remove or relocate unauthorized changes from local commits, and avoid case/Unicode path collisions. |
| \`different-readers\` | A single commit modifies paths with different reader sets, edits a file during a cross-boundary move, or moves private → broader in one commit. | Split commits by folder/reader set (\`git reset --soft origin/main\`). For broader → private, run exact \`git mv\` alone in commit 1, then edit in commit 2. For private → broader, copy in commit 1, delete source in commit 2. |
| \`fast-forward\` (\`fetch first\`) | Local \`main\` is behind \`origin/main\` (concurrent push or history rewrite) or a force push was attempted. | Run \`git pull --rebase\` (or \`git pull --rebase --depth=1\`), resolve any conflicts, and push again. Never force-push. |
| \`merge\` | Push contains a merge commit (e.g. from \`git pull --no-rebase\` or \`git merge\`). | Linearize local work onto \`origin/main\` using \`git pull --rebase\` (or \`git rebase --fork-point origin/main\`) and push again. |
| \`branch\` | Pushing a non-default branch, a tag, a branch deletion, or multiple refs. | Rebase your changes onto \`origin/main\` and push only \`main\` (\`git push origin HEAD:main\`). |
| \`format\` | Invalid \`.permissions\` / \`.org/*.yaml\` (strict YAML 1.2, > 64 KiB, rejected key, missing \`admin\` on \`inherit: false\`, undeclared identity/group, deleting an in-use group), reserved/ambiguous filename (e.g. \`.Permissions\`, case/Unicode duplicate), disallowed file under \`.org/\`, or symlink/submodule (\`.gitmodules\`). | Fix the file reported in the refusal line, amend or rewrite the offending local commit (\`git rebase -i origin/main\`), and push again. |
| \`file-too-large\` / \`push-too-large\` | A file in any pushed commit exceeds 100 MiB (Git LFS is not supported), or the pushed pack exceeds 256 MiB. | Remove the oversized file from *every* unpushed commit (\`git reset --soft origin/main\` and re-commit), or push smaller batches. |
| \`rate-limit\` (HTTP \`429\`) | Too many pushes from the same identity within one minute. | Wait ~60 seconds, batch commits into fewer pushes, and retry. |
| \`empty-commit\` | An unpushed commit changes no paths (e.g. \`--allow-empty\` or an emptied rebase commit). | Drop empty commits (\`git rebase origin/main\` or \`git rebase -i origin/main\`) and push again. |
| \`VIEW_DIFFERS\` warning (\`git-acl: warning: push accepted, but your view of the written commit differs...\`) | Push **succeeded**, but your filtered view SHA changed (for example after editing \`.permissions\`). | Do not re-push the same commit; run \`git pull --rebase\` (or \`git fetch && git reset --hard origin/main\`) before your next push. |
| \`upstream\` / \`push outcome unknown\` | Upstream rejected the write or the gateway could not confirm the write within its read-back window. | Run \`git fetch\` and inspect \`origin/main\` to check whether your commit landed before retrying; contact an administrator if \`upstream\` persists. |
| HTTP \`401\` | Missing, expired, or revoked token (Git automatically runs \`gfct auth git-credential erase\` to drop the bad ID token). | Run \`gfct auth whoami --url <gateway>\`; check \`GITFACET_CLIENT_ID\`/\`GITFACET_CLIENT_SECRET\` (service accounts) or re-run \`gfct auth login --url <gateway>\` (use \`--device --no-browser\` if headless). |
| HTTP \`403\` | Signed-in identity is not in \`.org/identities.yaml\`, lacks access, or the wrong profile is active. | Check \`gfct auth whoami\`, switch profiles (\`gfct auth switch --profile <name>\` or \`GF_PROFILE=<name>\`), or ask a repository admin to add the identity to \`.org/identities.yaml\`. |
| HTTP \`503\` | Transient gateway/upstream outage, view changed mid-request, concurrent push queue full, or invalid rules on \`main\` (\`access rules unavailable\`). Git preserves your token on \`503\`. | Wait briefly (respecting \`Retry-After\`) and retry. If \`access rules unavailable\` persists, ask a repository admin to fix invalid rules on \`main\`. |

## 7. Access Rules Format (Strict)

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

## 8. Common Recipes

- **Give a group write access:** create \`.org/groups/product.yaml\` (if missing), then set \`product/.permissions\` with \`inherit: true\` and \`"@product": write\`.
- **Make a folder private:** set \`finance/.permissions\` with \`inherit: false\` and grant \`"@finance": write\` plus at least one \`admin\`.
- **Onboard a teammate:** add them to \`.org/identities.yaml\` (requires root \`admin\`) and add them to the appropriate group or folder \`grants\`.

## Public agent documentation and integration boundaries

Machine-readable references are available without a session:

- \`/integrations\` is the integration catalog with copyable prompts.
- \`/docs.md\` is the raw Markdown reference for permissions, agent boundaries, and integrations.
- \`/llms-full.txt\` combines \`/llms.txt\`, \`/docs.md\`, and every integration prompt.
- \`/skill.md\` and \`/.well-known/skills/gitfacet/SKILL.md\` are the installable Agent Skill.

An agent can autonomously install \`gfct\` from \`/install.sh\`, exchange pre-provisioned
\`GITFACET_CLIENT_ID\` and \`GITFACET_CLIENT_SECRET\` at \`/api/oauth/token\`, clone/pull/push
ACL-filtered facets over Git Smart HTTP, read these public documents, and use the read-only
MCP connector after human OAuth with a \`user_*\` identity. MCP provides \`list_repositories\`,
\`search\`, \`fetch\`, and \`list_files\` for the latest \`main\` view. It accepts no \`mch_*\` machine
tokens, has no write tools, and does not expose commit history.

Workspace creation and onboarding, GitHub App or BYO GitHub connections, device approval at
\`/device\`, creating or rotating \`agent-*\` service accounts and \`mch_*\` secrets, member invites,
and outbound backup or sync configuration require a human browser session. Machine identities
are capped at \`write\`, so machine tokens cannot administer the control plane or permissions.
Non-\`main\` branches and native bidirectional Cloudflare Artifacts sync are not supported.

Cloudflare Artifacts V1 is an outbound filtered snapshot. Bind an Artifacts repository to an
\`agent-*\` identity, push the facet, and use the native \`@cloudflare/artifacts\` Kumo UI,
\`env.ARTIFACTS\`, and ArtifactFS with no custom SDK adapter. Artifacts tokens are repo-wide and
do not guarantee \`git push --force\` or orphan SHA-1 garbage collection. Rotate the repository
and revoke its tokens on ACL revocation. Enforce the 64 MiB push, 50,000 object, and 32 MiB
per-file limits. The \`cf.artifacts.repo.pushed\` Queue to GitFacet \`replay\` loop is V2.
ArtifactFS can consume a GitFacet Smart HTTP URL directly with \`gfct\` credentials because every
facet is standard Git.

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
