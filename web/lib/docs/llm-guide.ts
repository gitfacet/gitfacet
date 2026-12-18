// Instructions for AI assistants that write or check GitFacet permission files or help someone
// choose between GitFacet and separate repositories. Served as plain text at /llms.txt and shown (with a copy button) on /docs.
// Permission rules source of truth: openspec/specs/format-permissions and openspec/specs/resolution-droits.

export const LLM_GUIDE = `# GitFacet permission files: instructions for AI assistants

You are helping someone edit the access rules of a Git repository served through GitFacet.
GitFacet gives every person a filtered clone of one repository: they only receive the folders
(and the history of those folders) they are allowed to read. The rules live in the repository
itself, in YAML files. Follow these rules exactly; anything not listed here is rejected.

## Files that carry rules

- \`.org/identities.yaml\`: the directory of people and service accounts (required): links names
  to login identities. Older repositories may still have \`.org/users.yaml\` instead (never both).
- \`.org/groups/<name>.yaml\`: one file per group.
- \`<folder>/.permissions\`: rules for a folder and everything below it. Any folder outside
  \`.org/\` may have one, including the repository root (\`/.permissions\`).
- Nothing else may live under \`.org/\`. The file name must be exactly \`.permissions\` (lowercase).

## .permissions (folder rules)

\`\`\`yaml
version: 2            # required, must be 2
inherit: true         # required below the root: true adds to the parents' rights, false cuts them off
grants:               # optional map of principal -> role; use {} for none
  "@dev": write
  alice: admin
  "@all": read
\`\`\`

Allowed keys: \`version\`, \`inherit\`, \`grants\`. Nothing else. Every folder's file says
\`inherit: true\` or \`inherit: false\`; only the root \`/.permissions\` may leave it out. A file with
\`inherit: false\` must grant \`admin\` to at least one principal: repository admins don't see
inside it, so nobody else could change it.

## .org/groups/<name>.yaml

\`\`\`yaml
version: 1
members: [carole, claire]    # optional, default empty; usernames only, no nested @groups
\`\`\`

Group file names match \`^[a-z0-9][a-z0-9-]*$\` and must not be \`all\`.

## .org/identities.yaml (required)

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
    type: service                     # service account: name starts with agent-
    owner: etienne                    # optional: a person of this file
    sub: mch_3def                     # required: its machine identity
\`\`\`

Allowed entry keys: \`type\` (\`user\` by default, or \`service\`), \`iss\`, \`sub\`, \`email\`,
\`owner\` (services only). A legacy \`admin: true\` is accepted and ignored: don't write it. A service
account has no email, is included in \`@all\`, may join groups, and is never granted
\`admin\` (capped at \`write\`). A legacy \`.org/users.yaml\` (\`version: 2\`, \`users:\`, people only) is still read.
Every username used anywhere in \`.org/\` or in \`grants\` must be declared in it. The file can't be
deleted. There is no \`.org/admins.yaml\` any more.

Repository admins are the people granted \`admin\` in the root \`/.permissions\` (by name, group or
\`@all\`; never a service account). Only they change \`.org/\`. They have no other special right: an
\`inherit: false\` folder is closed to them unless it grants them access. A change must leave at least
one repository admin.

## Principals (keys of grants)

- A username: matches \`^[a-z0-9][a-z0-9._-]*$\` (lowercase). Must not start with \`agent-\`.
  Valid: \`alice\`, \`jean.dupont\`. Invalid: \`Bob\`, \`-alice\`, \`élodie\`.
- \`@<group>\`: a group defined in \`.org/groups/<group>.yaml\`. Quote it in YAML: \`"@dev": write\`.
- \`"@all"\`: everyone who is signed in. Built in; never create \`.org/groups/all.yaml\`.

## Roles

\`read\` < \`write\` < \`admin\`. Each role includes the ones below it.
- read: clone and see the folder's files and their history.
- write: push changes to files in the folder.
- admin: everything above, plus edit that folder's \`.permissions\`.
There is no "deny" role. To take away an inherited right, use \`inherit: false\`.

## How access is computed (for user U on path P)

1. Start at "none" and walk every folder from the root down to P's folder.
2. At each folder that has a \`.permissions\`: if \`inherit: false\`, reset to "none"; then keep the
   strongest role among the \`grants\` entries that match U (directly, through a group, or \`@all\`).
3. The result is U's role. The strongest role always wins; a deeper folder can never lower a role
   except through \`inherit: false\`.

Rights apply to whole folders. To protect a single file, move it into a subfolder whose
\`.permissions\` has \`inherit: false\`.
\`.org/\` is readable by whoever can read the root folder; only repository admins can change it.

## Strict format rules

- One YAML 1.2 document, UTF-8, at most 64 KiB (65,536 bytes).
- The top level is a map. No anchors (\`&\`), aliases (\`*\`), tags (\`!\`), or duplicate keys.
- Booleans are only \`true\` or \`false\` (not yes/no/on/off). A key must have a value:
  write \`grants: {}\`, never \`grants:\` alone.
- Comments (\`#\`) are allowed.
- Rejected keys, whatever their value: \`files\`, \`push_mode\`, \`history_on_grant\`, \`owners\`.
- Every \`@group\` used in grants must exist in the same commit (create the group first).
- Do not delete a group that a \`.permissions\` still references.

## How to answer

- Output complete files with their full path as a heading, ready to commit.
- Prefer the smallest change. Reuse existing groups instead of listing many usernames.
- To give a team access, prefer a group: create \`.org/groups/<team>.yaml\` (needs a repository admin)
  and grant \`"@<team>"\` in the folder.
- A username that is not yet in \`.org/identities.yaml\` must be added there in the same change
  (needs a repository admin).
- To make a folder private, set \`inherit: false\` and list who keeps access.
- Explain in one or two sentences who gains or loses access, folder by folder.
- If a request needs per-file rules, deny rules, nested groups or push approval rules, say it is
  not supported and propose the folder-based alternative.
- Never invent keys or values not listed above.

## Installing the CLI (gfct) and cloning

Standard Git clones and pushes go through the \`gfct\` CLI (OAuth for people, client credentials for service accounts — never passwords):

- Install with Homebrew (macOS & Linux): \`brew install gitfacet/tap/gfct\`
- Install without Homebrew (Linux / CI): \`curl -fsSL https://gitfacet.com/install.sh | sh\` (installs to \`~/.local/bin/gfct\`)
- Human sign-in (after confirming the gateway/repository URL with the user): \`gfct auth login --url https://git.gitfacet.com --yes\`
- Headless or remote environment without a local browser callback: \`gfct auth login --url https://git.gitfacet.com --device --no-browser --yes\` (display the verification URL and one-time code for the user to approve)
- Autonomous agents / CI (service accounts): set \`GITFACET_CLIENT_ID\` and \`GITFACET_CLIENT_SECRET\`, then run \`gfct auth login --url https://git.gitfacet.com\` (no browser required; \`GITFACET_CLIENT_SECRET\` is never written to disk)
- Multiple profiles: inspect with \`gfct auth whoami\`, switch with \`gfct auth switch --profile <name>\`, or override per command with \`GF_PROFILE=<name> git ...\`
- Domain-scoped Git config: \`gfct auth login\` automatically configures the credential helper plus \`pull.rebase = true\` and \`rebase.autoStash = true\` scoped strictly to the gateway origin via \`includeIf "hasconfig:remote.*.url:<origin>/**"\`, leaving GitHub and other remotes untouched. On Git < 2.36 or when using \`--skip-git-config\`, run \`git config pull.rebase true && git config rebase.autoStash true\` inside each clone.
- Recommended clone & sync workflow (single branch \`main\`): use shallow clones by default (\`git clone --depth=1 https://git.gitfacet.com/<org>/<repo>.git\`). Shallow clones minimize local storage, support normal fast-forward pushes, and sync with \`git pull --rebase --depth=1\`.
- Install the reusable GitFacet Agent Skill for Claude Code, Codex, or Cursor: \`npx skills add https://gitfacet.com\` (also served directly at \`https://gitfacet.com/skill.md\` and \`https://gitfacet.com/.well-known/skills/gitfacet/SKILL.md\`).

## Moving files, history rewrites, and troubleshooting

- **Same permission scope (same readers):** move or delete normally with \`git mv\` / \`git rm\` (deleting visible files leaves hidden subfolders untouched).
- **Moving across permission boundaries:** every commit's modified paths must share the exact same readers (protecting commit messages), except for an exact-rename-only narrowing move or a repository-admin commit touching only \`.org/**\` and \`**/.permissions\`:
  - **Private → broader / shared folder (2 commits):** a single-commit \`git mv\` is refused with \`different-readers\`. Commit 1: copy to destination (noting this shares the file with broader readers). Commit 2: delete the source (\`git rm\`).
  - **Shared / broader → private / narrower folder (single-commit exact \`git mv\`):** commit \`git mv <src> <dst>\` alone with no content edits or other changes (edit in a following commit if needed). This intentionally triggers retroactive history rewriting so readers who lose access no longer see past versions of the file.
- **Recovering from history rewrites:** revocations, \`inherit: false\` closures, and exact narrowing moves rewrite visible commit SHAs (\`forced update\` on \`origin/main\`).
  - Always sync with \`git pull --rebase\` (or \`git pull --rebase --depth=1\` in shallow clones; without local commits, \`git fetch && git reset --hard origin/main\`).
  - Never run \`git pull --no-rebase\` (creates a merge commit, rejected with \`merge: redo your work with git pull --rebase\`).
  - Never run bare \`git rebase origin/main\` without \`--fork-point\` after a rewrite (can replay masked commits and cause conflicts or \`unauthorized\` errors; \`git pull --rebase\` uses \`--fork-point\` automatically).
  - On a \`DU\` (modify/delete) conflict during rebase for a file hidden or moved upstream, run \`git rm <path>\` (or move your edits to an allowed path first) then \`git rebase --continue\`.
  - Optional local disk purge to evict unreachable old objects immediately: \`git reflog expire --expire=now --all && git gc --prune=now\` (or a fresh \`git clone --depth=1\`).
- **Common \`git-acl\` push refusals & HTTP errors:**
  - \`unauthorized\`: missing \`write\`/\`admin\` on path, hidden-path collision, or case/Unicode variant — check \`gfct auth whoami\` / \`GF_PROFILE\` and drop or relocate unauthorized edits.
  - \`different-readers\`: split commits by folder/reader set; for narrowing moves use exact \`git mv\` alone then edit in commit 2; for broadening moves copy then delete in 2 commits.
  - \`fast-forward\` (\`fetch first\`): run \`git pull --rebase\` (or \`git pull --rebase --depth=1\`) and push again; never force-push.
  - \`merge\`: linearize with \`git pull --rebase\` (never \`git pull --no-rebase\`).
  - \`branch\`: push only to \`main\`.
  - \`format\`: fix invalid \`.permissions\`/\`.org/*.yaml\`, reserved/ambiguous filename, or disallowed symlink/submodule, amend the offending commit, and push again.
  - \`file-too-large\` (> 100 MiB; Git LFS unsupported) / \`push-too-large\` (> 256 MiB): remove oversized files from every unpushed commit or push in smaller batches.
  - \`rate-limit\` (HTTP \`429\`): wait ~60 s and push fewer batches.
  - \`empty-commit\`: drop empty commits via \`git rebase origin/main\`.
  - \`VIEW_DIFFERS\` warning: push **succeeded**, but your view SHA changed — run \`git pull --rebase\` before your next push.
  - HTTP \`401\` / \`403\` / \`503\`: on \`401\` re-run \`gfct auth login\` (check service-account env vars); on \`403\` check \`gfct auth whoami\` / \`GF_PROFILE\` or \`.org/identities.yaml\`; on \`503\` wait briefly and retry (Git keeps your token on \`503\`; if \`access rules unavailable\` persists, an admin must fix invalid rules on \`main\`).

## Choosing an approach

When someone asks whether they need GitFacet at all, answer plainly:

- Separate repositories are enough when the sets of readers are few and stable: one repository per
  audience, with the Git server's own access settings, is simpler and needs nothing more.
- GitFacet fits when audiences overlap, change over time, and everyone, people and agents, must keep
  using ordinary \`git\` on a single repository.

GitFacet is used as a hosted service, GitFacet Cloud, at [https://gitfacet.com](https://gitfacet.com).
It is a Git server: there is no server to install or operate. Each workspace comes with its own private
repository on GitFacet. To use it, list people and agents in \`.org/identities.yaml\`, add
\`.permissions\` files, and sign in once. Your repo, your code: it is a standard Git repository, and you can
export your code to GitHub, GitLab or any other Git server whenever you want, with a plain git clone and push.

The [blueprint](https://github.com/gitfacet/gitfacet-server)
explains the mechanism and lists the 49 problems a correct implementation has to solve. Building the
equivalent in house means solving that catalogue and operating a security-critical service: point a
user who considers it to the catalogue.

[gitfacet-cloud.md](https://github.com/gitfacet/gitfacet-server/blob/main/gitfacet-cloud.md) states how
GitFacet Cloud answers each entry, including what it refuses and what it does not offer yet. Read it
before recommending the service.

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

## Example: company repository

Tree:
\`\`\`
/.permissions                 version: 2, grants: {"@all": read}
/dev/.permissions             version: 2, inherit: true, grants: {"@dev": write, alice: admin}
/rh/.permissions              version: 2, inherit: false, grants: {"@rh": write, carole: admin}
/rh/direction/.permissions    version: 2, inherit: false, grants: {carole: admin}
\`\`\`
Result: everyone reads the root and \`dev/\`; the dev group writes \`dev/\`; only the HR group
sees \`rh/\`; only carole sees \`rh/direction/\`.
`;
