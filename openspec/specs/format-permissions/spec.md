# format-permissions — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/format-permissions/spec.md`, consolidated on December 9, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) (ADR-001: folder granularity, built-in `@all`, agents out of scope) and the scenarios of [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md) (`M12`, `A15`, `S09`, `S10`, `M14`, `C08`). Implementation status: the parser in `server/crates/acl` already reads the permission files; the push-time validation described here is to be built with push control. Built-in `@all` and the refusal of `.org/groups/all.yaml` remain to be wired into the code.

## Purpose

Define the exact syntax of the permission files that the git-acl gateway accepts: `.org/users.yaml`, `.org/groups/<name>.yaml` and the `.permissions` files of each folder. Principle: everything the MVP does not enforce is refused at push validation, never accepted then ignored. Single, bounded exception: read compatibility with the historical v2 format, for the existing demo repository `etdej/git-acl-demo`.

Terms: YAML is the text format of these files (keys and values, indentation); the MVP follows its version 1.2. An "identifier" is the short name of a person (`alice`). A "principal" is what a right is given to: an identifier, or a group written `@name`. The "upstream repository" is the authoritative Git repository (GitHub in production, local repository in a container in the E2E suite); "the head of `main`" is its latest commit on the `main` branch. A "super-admin" is a name whose entry in `.org/users.yaml` has `admin: true`. A "regular expression" is a pattern that describes the accepted texts; each one comes with a sentence and examples.

Push refusals follow the format of the `controle-push` capability (`remote: git-acl: refusé : <path> : <code> : <explanation>`). A format error is only reported on a path the person is allowed to write: otherwise the refusal is the single one for unauthorized writes (priority `non-autorise` > `format` > `lecteurs-differents`, `controle-push` capability). The explanations quoted below are the gateway's literal output.

## Requirements

### Requirement: Recognized permission files
The gateway SHALL treat as permission files exactly: the required directory `.org/users.yaml` (ADR-011, ADR-012), `.org/groups/<name>.yaml`, and any file named exactly `.permissions` placed in a folder outside `.org/`, including the root. Any other file under `.org/` (including a `.permissions`, `.org/agents.yaml`, agents being out of scope, and the former `.org/admins.yaml`) MUST be refused at push time; deleting a former `.org/admins.yaml` is accepted. A file whose name equals `.permissions` up to case without being exactly `.permissions` MUST be refused everywhere.

#### Scenario: ordinary file under .org refused
- **GIVEN** etienne, super-admin, has a clone of his view
- **WHEN** he pushes a commit that creates `.org/notes.md` or `.org/agents.yaml`
- **THEN** the push is refused with `remote: git-acl: refusé : <path> : format : fichier non autorisé dans .org/` ("file not allowed in .org/")
- **AND** the upstream repository is not modified

#### Scenario: case variant of .permissions refused (C08)
- **WHEN** alice, admin of `dev/`, pushes a file `dev/.Permissions`
- **THEN** the push is refused with `remote: git-acl: refusé : dev/.Permissions : format : nom réservé, seul .permissions (en minuscules) est accepté` ("reserved name, only .permissions (lowercase) is accepted")
- **AND** in a folder where the person cannot write (`rh/direction/.Permissions` pushed by claire), the only reason is `non-autorise`

#### Scenario: .permissions at the root recognized
- **GIVEN** the `/.permissions` file of the reference set (`@all: read`)
- **WHEN** the gateway reads the permissions at the head of `main`
- **THEN** this file is validated and its `grants` apply to the whole repository outside `.org/`

### Requirement: Common YAML rules
Each permission file MUST be a single YAML 1.2 document, encoded in UTF-8, of limited size (requirement "Limited size of a permission file"), whose root is a map (keys → values). YAML anchors, aliases and tags (reference and typing mechanisms) MUST be refused, as well as duplicate keys and any key not listed by this format. `#` comments are allowed and have no effect.

#### Scenario: unknown key refused (M12b)
- **WHEN** alice, admin of `dev/`, pushes a `dev/.permissions` that contains `foo: bar`
- **THEN** the push is refused with `remote: git-acl: refusé : dev/.permissions : format : clé inconnue « foo »` ("unknown key "foo"")

#### Scenario: unreadable YAML refused (M12a)
- **WHEN** alice pushes a `dev/.permissions` whose indentation is broken
- **THEN** the push is refused with the `format` code, the path `dev/.permissions` and the line number of the error
- **AND** the service stays healthy (`/ready` = 200)

### Requirement: Limited size of a permission file
A permission file MUST measure at most 64 KiB (65,536 bytes; 1 KiB = 1,024 bytes), measured on its content as stored in Git. At push time, a bigger file MUST be refused with the `format` code and the explanation `fichier de droits de <taille> octets, limite 65536 octets` ("permission file of <size> bytes, limit 65536 bytes"). At the head of `main`, it is an invalid permission file like any other.

#### Scenario: file of 65,537 bytes refused (M12f)
- **WHEN** alice, admin of `dev/`, pushes a `dev/.permissions` of 65,537 bytes, otherwise valid
- **THEN** the push is refused with a single line: `remote: git-acl: refusé : dev/.permissions : format : fichier de droits de 65537 octets, limite 65536 octets`

#### Scenario: file too big in a non-writable folder
- **WHEN** claire, who does not see `rh/direction/`, pushes a `rh/direction/.permissions` of 70,000 bytes
- **THEN** the push is refused with a single line, with the `non-autorise` code, without the size or the limit

### Requirement: Strict types
A present key MUST have a value of the expected type. Only `true` and `false` SHALL be booleans: `yes`, `no`, `on`, `off` and their variants MUST be refused where a boolean is expected. A key followed by nothing (null value) MUST be refused.

#### Scenario: old-style boolean refused
- **WHEN** carole pushes a `rh/direction/.permissions` containing `inherit: no`
- **THEN** the push is refused with the `format` code and the message `inherit doit être true ou false` ("inherit must be true or false")

#### Scenario: key without value refused
- **WHEN** alice pushes a `dev/.permissions` that contains the line `grants:` followed by no entry
- **THEN** the push is refused with the `format` code and the message `grants doit être un dictionnaire (écrire grants: {} pour n'en donner aucun)` ("grants must be a map (write grants: {} to give none)")

### Requirement: Fields of a .permissions file
A `.permissions` SHALL accept exactly these keys: `version` (integer, mandatory, only value `2`), `inherit` (boolean, optional, default `true`) and `grants` (map principal → role, optional). `grants` absent or equal to `{}` SHALL mean that the folder gives no right of its own: only inheritance (if `inherit` is `true`) and the super-admins apply. Rights apply to a whole folder (folder granularity, ADR-001); to restrict a file, it is placed in a subfolder whose `.permissions` contains `inherit: false`.

#### Scenario: valid minimal file
- **GIVEN** the file `dev/.permissions` containing `version: 2` and `grants: {"@dev": write, "alice": admin}`
- **WHEN** alice pushes it
- **THEN** the format validation succeeds, and `inherit` is `true` since it is absent

#### Scenario: version absent or different from 2
- **WHEN** carole pushes a `rh/.permissions` without a `version` key, then another one with `version: 1`
- **THEN** both pushes are refused with the `format` code and the message `version doit valoir 2` ("version must be 2")

#### Scenario: closed folder without own rights
- **WHEN** etienne pushes an `archives/.permissions` containing `version: 2`, `inherit: false` and `grants: {}`
- **THEN** the format validation succeeds, and only the super-admins then have access to `archives/`

### Requirement: Keys not supported at push time
The keys `files` (per-file rights), `push_mode` (mandatory routing through a pull request), `history_on_grant` (full history on grant) and `owners` (group owners) MUST be refused at push time in any permission file, whatever their value, including `push_mode: direct` and `history_on_grant: none`. The message SHALL say why and, for `files`, that a file to restrict is placed in a subfolder whose `.permissions` contains `inherit: false`.

#### Scenario: files refused (M12c)
- **WHEN** alice, admin of `dev/`, pushes a `dev/.permissions` that contains `files: {"choix-tech.md": {grants: {"@managers": read}}}`
- **THEN** the push is refused with `remote: git-acl: refusé : dev/.permissions : format : clé « files » non prise en charge, placez le fichier dans un sous-dossier avec inherit: false` ("key "files" not supported, put the file in a subfolder with inherit: false")

#### Scenario: push_mode refused whatever its value
- **WHEN** alice pushes a `dev/.permissions` that contains `push_mode: direct`, then etienne a `.org/groups/dev.yaml` that contains `push_mode: pr`
- **THEN** both pushes are refused with the `format` code and the message `clé « push_mode » non prise en charge (tout push va directement sur main)` ("key "push_mode" not supported (every push goes directly to main)")

#### Scenario: history_on_grant refused whatever its value
- **WHEN** alice pushes a `dev/.permissions` that contains `history_on_grant: none`
- **THEN** the push is refused with the `format` code and the message `clé « history_on_grant » non prise en charge (rien d'antérieur à l'octroi n'est montré)` ("key "history_on_grant" not supported (nothing prior to the grant is shown)")

### Requirement: Read compatibility with the historical v2 format
On read only (clone, fetch), the gateway SHALL accept permission files in the historical v2 format (`docs/archive/permissions-spec.md`) as they exist in the demo repository `etdej/git-acl-demo`: `files:` entries applied according to their historical semantics (restriction or widening of a direct child file), keys `push_mode`, `history_on_grant` and `owners` read without effect, `version: 1` accepted. Such a state is therefore not an "invalid permission file" on read. This tolerance MUST NOT extend to the push: any pushed commit that adds or modifies a permission file is validated against the format of this capability. It SHALL be removed once the demo repository has been migrated.

#### Scenario: demo repository served
- **GIVEN** `etdej/git-acl-demo`, one `.permissions` of which contains `files:`
- **WHEN** claire clones through the gateway (`tests/e2e/` suite, scenario 13)
- **THEN** her view is served according to the historical semantics, without a 503 answer

#### Scenario: modification of a historical file at push time
- **GIVEN** the same repository
- **WHEN** an admin of the folder pushes a modification of this `.permissions` that keeps `files:`
- **THEN** the push is refused with the `format` code (requirement "Keys not supported at push time")

### Requirement: Directory of people (.org/users.yaml)
The directory is required: it MUST exist at the head of `main`, and a state of the rules without it is invalid (requirement "Invalid permission files at the head of main"). It SHALL have the form `version: 2` then `users:`, a map name → entry. An entry has the keys `admin` (boolean, optional, default `false`: `true` makes the name a super-admin), `iss` (OIDC issuer, optional: absent, any issuer accepted by the gateway), `sub` (`sub` claim at the issuer) and `email` (verified email, for a pending link), and at least `sub` or `email`. Any other key MUST be refused. At least one entry MUST have `admin: true`. A name MUST follow the rule for names (lowercase, no `agent-` prefix). Two entries MUST NOT share the same (`iss`, `sub`) pair or the same email (case ignored). Every person cited by a group or a `grants` key MUST be declared, `agent-…` names excepted. Only a super-admin writes the directory, like all of `.org/`. A directory error MUST be a push refusal (code `format`), since the pushed head would otherwise make the repository unavailable. There is no `.org/admins.yaml` any more (ADR-012): a leftover one grants nothing.

#### Scenario: deletion refused (S09)
- **WHEN** antoine pushes `git rm .org/users.yaml`
- **THEN** the push is refused with `remote: git-acl: refusé : .org/users.yaml : format : .org/users.yaml is required`

#### Scenario: no super-admin left (M14c)
- **WHEN** antoine pushes a `.org/users.yaml` where no entry has `admin: true`
- **THEN** the push is refused with the code `format` and the message `users must contain at least one entry with admin: true`

#### Scenario: former format refused
- **WHEN** etienne pushes a `.org/users.yaml` with `version: 1`, or adds a `.org/admins.yaml`
- **THEN** the push is refused with the code `format` (`version doit valoir 2`, or `fichier non autorisé dans .org/`)

#### Scenario: typo in a super-admin's name
- **GIVEN** etienne renames his own entry `etiene` by mistake
- **WHEN** he pushes this `.org/users.yaml` while `users/etienne/.permissions` still grants `etienne: admin`
- **THEN** the push is refused with the code `format` and a message citing `"etienne" absent de .org/users.yaml`

#### Scenario: name cited but not declared
- **GIVEN** `.org/users.yaml` declares etienne and claire
- **WHEN** etienne pushes a `dev/.permissions` containing `alice: write`
- **THEN** the push is refused with the code `format` and a message citing `"alice" absent de .org/users.yaml`

#### Scenario: same sub for two names
- **WHEN** etienne pushes a directory where `a` and `b` have the same `iss` and the same `sub`
- **THEN** the push is refused with the code `format`; the same `sub` at two different issuers is accepted

### Requirement: Principals and roles
In `grants`, a key MUST be either an identifier, or `@all`, or `@` followed by a group that exists in the repository state produced by this commit. An identifier MUST match the regular expression `^[a-z0-9][a-z0-9._-]*$` (a lowercase letter or a digit, then lowercase letters, digits, dots, hyphens or underscores: `alice` and `jean.dupont` valid, `Bob`, `-alice` and `élodie` invalid) and MUST NOT start with `agent-`, a prefix reserved for future agent accounts (out of scope, ADR-001). A value MUST be `read`, `write` or `admin`. No explicit deny exists: removing an inherited right goes through `inherit: false`.

#### Scenario: non-existent group refused (M12e)
- **WHEN** alice pushes a `dev/.permissions` containing `"@fantome": read`
- **THEN** the push is refused with the `format` code and the message `groupe inconnu « fantome »` ("unknown group "fantome"")

#### Scenario: group created in an earlier commit of the same push
- **GIVEN** etienne creates `.org/groups/marketing.yaml` in a first commit, then adds `"@marketing": read` in `dev/.permissions` in a second one
- **WHEN** he pushes both commits together
- **THEN** the format validation succeeds; in the reverse order, the push is refused with `groupe inconnu « marketing »`

#### Scenario: deletion of a group still in use (S10)
- **WHEN** etienne, super-admin, pushes the deletion of `.org/groups/dev.yaml`, still cited by `dev/.permissions`
- **THEN** the push is refused with the `format` code and the message `groupe « dev » encore utilisé par dev/.permissions` ("group "dev" still used by dev/.permissions")

#### Scenario: invalid identifiers
- **WHEN** alice pushes a `dev/.permissions` whose `grants` cites `"Bob": write`, then another one that cites `"agent-ci": read`
- **THEN** both pushes are refused with the `format` code and a message `principal invalide « … »` ("invalid principal "…"")

#### Scenario: unknown role refused (M12d)
- **WHEN** alice pushes a `dev/.permissions` containing `"@dev": owner`
- **THEN** the push is refused with the `format` code and the message `rôle inconnu « owner » (read, write ou admin)` ("unknown role "owner" (read, write or admin)")

### Requirement: Role keywords and user-facing labels
The role keywords in `.permissions` files SHALL stay `read`, `write` and `admin`. They match the names of GitHub's repository roles (Read, Write, Admin), which the target audience already knows, and renaming them would break existing files. Interfaces (web app, CLI output meant for people) SHALL show a role with the label and description below, never the raw keyword alone:

| Keyword | Label | Description |
|---|---|---|
| `admin` | Full access | Read, edit, and manage access |
| `write` | Can edit | Read and edit |
| `read` | Can view | Read only |

`admin` on a folder means "manage who has access here", as GitHub's Admin does on a repository. It is shown as "Full access" because on a single folder "Admin" reads as control over the whole workspace. The word "Admin" SHALL be kept for the two roles that do not apply to a folder: the super-admin (`admin: true` in `.org/users.yaml`, which overrides every folder) and the workspace administrator role of the web app (`org:admin`). An access explanation SHALL name the source of the role, for example "Full access · via super-admin" or "Full access · via @dev on dev/".

Background (GitHub, for reference): repository roles are Read (`pull` in the API), Triage, Write (`push`), Maintain and Admin; Admin is the only one that can manage access. Organization roles are Owner, Member and specialized roles (Moderator, Billing manager, Security manager), plus outside collaborators who are not members. An organization's base permission gives every member a minimum role on every repository, which teams and individual grants can raise but never lower. If git-acl ever needs a level between `write` and `admin`, GitHub's Maintain ("can change settings, cannot grant access") is the precedent; if the super-admin is renamed, "Owner" is the GitHub equivalent.

#### Scenario: folder role shown with its label
- **GIVEN** `dev/.permissions` contains `"alice": admin`
- **WHEN** alice opens `dev/` in the web app
- **THEN** her access is shown as "Full access" with the description "Read, edit, and manage access", not as "Admin"

#### Scenario: super-admin keeps the word Admin
- **GIVEN** etienne has `admin: true` in `.org/users.yaml`
- **WHEN** his access to `rh/direction/` is explained
- **THEN** the role is shown as "Full access" and its source as "via super-admin"

### Requirement: Built-in @all group
`@all` SHALL designate any identity authenticated by the identity building block (`identite` capability), without a file and without a list to keep up to date. The file `.org/groups/all.yaml` MUST be refused at push time, since this name is reserved. On read (compatibility, requirement above), a historical `.org/groups/all.yaml` SHALL be ignored: `@all` stays built in.

#### Scenario: all.yaml refused (A15c)
- **WHEN** antoine, super-admin, pushes a commit that creates `.org/groups/all.yaml`
- **THEN** the push is refused with the `format` code and the message `le groupe « all » est intégré, supprimez .org/groups/all.yaml` ("the "all" group is built in, delete .org/groups/all.yaml")

#### Scenario: new employee covered without modification (L09)
- **GIVEN** zoe, authenticated, absent from all the files of `.org/`
- **WHEN** she clones
- **THEN** she receives the rights granted to `@all`

### Requirement: Group files
A `.org/groups/<name>.yaml` file SHALL have a `<name>` matching `^[a-z0-9][a-z0-9-]*$` (lowercase letters, digits, hyphens, no hyphen at the start), other than `all`, and accept exactly `version` (integer, mandatory, only value `1`) and `members` (list of identifiers, optional, default empty). The `owners` key MUST be refused: only super-admins modify `.org/`. Duplicates and nested groups (`@x`) MUST be refused in `members`.

#### Scenario: valid group
- **WHEN** etienne pushes `.org/groups/rh.yaml` containing `version: 1` and `members: [carole, claire]`
- **THEN** the format validation succeeds

#### Scenario: owners refused
- **WHEN** etienne pushes a `.org/groups/rh.yaml` that contains `owners: [carole]`
- **THEN** the push is refused with the `format` code and the message `clé « owners » non prise en charge (seuls les super-admins modifient .org/)` ("key "owners" not supported (only super-admins modify .org/)")

#### Scenario: nested group refused
- **WHEN** etienne pushes a `.org/groups/rh.yaml` whose `members` contains `@rh-directors`
- **THEN** the push is refused with the `format` code and the message `groupe imbriqué interdit « @rh-directors »` ("nested group forbidden "@rh-directors"")

#### Scenario: invalid file name refused
- **WHEN** etienne pushes `.org/groups/Direction RH.yaml` or `.org/groups/-rh.yaml`
- **THEN** the push is refused with the `format` code and the message `nom de groupe invalide` ("invalid group name"), whereas `.org/groups/rh-directors.yaml` is accepted

### Requirement: Invalid permission files at the head of main
If an invalid permission file (outside read compatibility), including one of more than 64 KiB, is at the head of `main` (only possible outside the gateway, while the branch rule is lifted or by direct injection into the test suite's upstream), the gateway MUST refuse every Git operation with HTTP code 503, without serving anything, and `GET /ready` MUST answer 503. The message MUST be generic except for the super-admins of the last valid permissions state, who receive the file name and the reason. The service SHALL resume by itself, without a restart, as soon as a commit fixes the file.

#### Scenario: broken file injected into the upstream (L14)
- **GIVEN** a `dev/.permissions` with broken YAML is written directly into the upstream
- **WHEN** bob, then antoine, run `git fetch`
- **THEN** both receive HTTP 503; bob receives `dépôt indisponible : droits en cours de correction, réessayez plus tard` ("repository unavailable: permissions being fixed, try again later"), without a file name
- **AND** after the fix in the upstream, the next `git fetch` succeeds without restarting the gateway
