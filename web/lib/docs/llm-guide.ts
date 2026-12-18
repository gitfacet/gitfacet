// Instructions for AI assistants that write or check GitFacet permission files or help someone
// choose between GitFacet and separate repositories. Served as plain text at /llms.txt and shown (with a copy button) on /docs.
// Permission rules source of truth: openspec/specs/format-permissions and openspec/specs/resolution-droits.

import { guides } from "../guides.ts";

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

Standard Git clones and pushes go through the \`gfct\` CLI:

- Install with Homebrew (macOS & Linux): \`brew install gitfacet/tap/gfct\`
- Install without Homebrew (Linux / CI): \`curl -fsSL https://gitfacet.com/install.sh | sh\` (installs to \`~/.local/bin/gfct\`)
- Sign in non-interactively (after confirming the repository URL with the user): \`gfct auth login --url <repo-url> --yes\`
- In a headless or remote environment without a local browser callback: \`gfct auth login --url <repo-url> --device --no-browser --yes\` (display the verification URL and one-time code for the user to approve)
- Clone the repository: \`git clone <repo-url>\`
- Install the reusable GitFacet agent skill for Claude Code, Codex, or Cursor: \`npx skills add https://gitfacet.com\` (or fetch \`https://gitfacet.com/skill.md\`)

## Setup and migration guides

[Choose a starting point](https://gitfacet.com/guides) for a tailored setup prompt or a step-by-step walkthrough.

${guides.map(({ slug, title }) => `- [${title}](https://gitfacet.com/guides/${slug})`).join("\n")}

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
