## Purpose

Define the exact syntax of the permission files that the git-acl gateway accepts in the MVP (minimum viable product): `.org/admins.yaml`, `.org/groups/<name>.yaml`, `.org/agents.yaml` and the `.permissions` files of each folder. It is a strict subset of the `version: 2` format of `docs/permissions-spec.md`. Principle: everything the MVP does not enforce is refused at validation, never accepted then ignored.

Terms: YAML is the text format of these files (keys and values, indentation); the MVP follows its version 1.2. An "identifier" is the short name of a person or an agent (`alice`, `agent-brain`). A "principal" is what a right is given to: an identifier, or a group written `@name`. The "upstream repository" is the GitHub repository that is authoritative; "the head of `main`" is its latest commit on the `main` branch. A "super-admin" is an identifier listed in `.org/admins.yaml`. A "regular expression" is a pattern that describes the accepted texts; each one comes here with a sentence and examples. The complete examples taken from `brain/` are in `design.md`, section "File format: complete examples".

Push refusals follow the format of the `controle-push` capability (`remote: git-acl: refusé : <path> : <code> : <explanation>`). A format error is only reported on a path the person is allowed to write: otherwise the refusal is the single one for unauthorized writes (`controle-push` capability).

## ADDED Requirements

### Requirement: Recognized permission files
The gateway SHALL treat as permission files exactly: `.org/admins.yaml`, `.org/groups/<name>.yaml`, `.org/agents.yaml`, and any file named exactly `.permissions` placed in a folder outside `.org/`, including the root. Any other file under `.org/` (including a `.permissions`) MUST be refused at push time. A file whose name equals `.permissions` up to case without being exactly `.permissions` MUST be refused everywhere.

#### Scenario: ordinary file under .org refused
- **GIVEN** Étienne, super-admin, has a clone of his view
- **WHEN** he pushes a commit that creates `.org/notes.md`
- **THEN** the push is refused with `remote: git-acl: refusé : .org/notes.md : format : fichier non autorisé dans .org/` ("file not allowed in .org/")
- **AND** the upstream repository is not modified

#### Scenario: case variant of .permissions refused
- **WHEN** Alice, admin of `dev/`, pushes a file `dev/.Permissions`
- **THEN** the push is refused with `remote: git-acl: refusé : dev/.Permissions : format : nom réservé, seul .permissions (en minuscules) est accepté` ("reserved name, only .permissions (lowercase) is accepted")
- **AND** the reason is that, on a workstation that does not distinguish case (macOS and Windows by default), this file would replace the real `.permissions`
- **AND** this is the only reason reported for this path, even if `dev/.permissions` exists (`controle-push` capability, requirement "A single reason per path"); in a folder where the person cannot write, the only reason is `non-autorise`

#### Scenario: .permissions at the root recognized
- **GIVEN** the `/.permissions` file of migrated `brain/`
- **WHEN** the gateway reads the permissions at the head of `main`
- **THEN** this file is validated and its `grants` apply to the whole repository outside `.org/`

### Requirement: Common YAML rules
Each permission file MUST be a single YAML 1.2 document, encoded in UTF-8, of limited size (requirement "Limited size of a permission file"), whose root is a map (keys → values). YAML anchors, aliases and tags (reference and typing mechanisms) MUST be refused, as well as duplicate keys and any key not listed by this format. `#` comments are allowed and have no effect.

#### Scenario: unknown key refused
- **GIVEN** Carole, admin of `rh/`
- **WHEN** she pushes a `rh/.permissions` that contains `deny: {bob: read}`
- **THEN** the push is refused with `remote: git-acl: refusé : rh/.permissions : format : clé inconnue « deny »` ("unknown key "deny"")

#### Scenario: duplicate key refused
- **GIVEN** a `dev/.permissions` that contains the `grants` key twice
- **WHEN** Alice, admin of `dev/`, pushes it
- **THEN** the push is refused with the code `format` and the message `clé en double « grants »` ("duplicate key "grants"")

#### Scenario: unreadable YAML refused
- **GIVEN** a `rh/.permissions` whose indentation is broken
- **WHEN** Carole pushes it
- **THEN** the push is refused with the code `format`, the path `rh/.permissions` and the line number of the error

### Requirement: Limited size of a permission file
A permission file MUST measure at most 64 KiB (kibibytes; 1 KiB = 1,024 bytes), i.e. 65,536 bytes, measured on its content as stored in Git, in bytes. At push time, a bigger file MUST be refused with the code `format` and the explanation `fichier de droits de <taille> octets, limite 65536 octets` ("permission file of <size> bytes, limit 65536 bytes"), with the observed size written in digits without separator, without any other reason for this path. At the head of `main`, it is an invalid permission file like any other.

#### Scenario: file of 65,536 bytes accepted
- **GIVEN** a valid `.org/groups/dev.yaml` of exactly 65,536 bytes (about 4,000 members)
- **WHEN** Étienne, super-admin, pushes it
- **THEN** the format validation succeeds

#### Scenario: file of 65,537 bytes refused
- **GIVEN** a `dev/.permissions` of 65,537 bytes, otherwise valid
- **WHEN** Alice, admin of `dev/`, pushes it
- **THEN** the push is refused with a single line for this path: `remote: git-acl: refusé : dev/.permissions : format : fichier de droits de 65537 octets, limite 65536 octets`
- **AND** the upstream repository is not modified

#### Scenario: file too big in a non-writable folder
- **WHEN** claire, who does not see `rh/direction/`, pushes a `rh/direction/.permissions` of 70,000 bytes
- **THEN** the push is refused with a single line for this path, with the code `non-autorise` (`controle-push` capability, requirement "A single reason per path"), without the size or the limit

### Requirement: Strict types
A present key MUST have a value of the expected type; a value of another type is refused. Only `true` and `false` SHALL be booleans: `yes`, `no`, `on`, `off` and their variants MUST be refused where a boolean is expected. A key followed by nothing (null value) MUST be refused.

#### Scenario: old-style boolean refused
- **WHEN** Carole pushes a `rh/direction/.permissions` containing `inherit: no`
- **THEN** the push is refused with the code `format` and the message `inherit doit être true ou false` ("inherit must be true or false")

#### Scenario: key without value refused
- **WHEN** Alice pushes a `dev/.permissions` that contains the line `grants:` followed by no entry
- **THEN** the push is refused with the code `format` and the message `grants doit être un dictionnaire (écrire grants: {} pour n'en donner aucun)` ("grants must be a map (write grants: {} to give none)")

### Requirement: Fields of a .permissions file
A `.permissions` SHALL accept exactly these keys: `version` (integer, mandatory, only value `2`), `inherit` (boolean, optional, default `true`) and `grants` (map principal → role, optional). `grants` absent or equal to `{}` SHALL mean that the folder gives no right of its own: only inheritance (if `inherit` is `true`) and the super-admins apply.

#### Scenario: valid minimal file
- **GIVEN** the file `dev/.permissions` containing `version: 2` and `grants: {"@dev": write, "alice": admin}`
- **WHEN** Alice pushes it
- **THEN** the format validation succeeds
- **AND** `inherit` is `true` since it is absent

#### Scenario: version absent or different from 2
- **GIVEN** a `rh/.permissions` without a `version` key, then another one with `version: 1`
- **WHEN** Carole pushes each of them
- **THEN** both pushes are refused with the code `format` and the message `version doit valoir 2` ("version must be 2")

#### Scenario: closed folder without own rights
- **WHEN** Étienne pushes an `archives/.permissions` containing `version: 2`, `inherit: false` and `grants: {}`
- **THEN** the format validation succeeds, and only the super-admins then have access to `archives/`

### Requirement: Keys not supported in the MVP
The keys `files` (per-file rights), `push_mode` (mandatory routing through a pull request) and `history_on_grant` (full history on grant) MUST be refused in any permission file, whatever their value, including `push_mode: direct` and `history_on_grant: none`. The message SHALL say why and, for `files`, that a file to restrict is placed in a subfolder whose `.permissions` contains `inherit: false`.

#### Scenario: current brain/rh/.permissions refused
- **GIVEN** the current `rh/.permissions` of `brain/`, which contains `files: {"grille-salaires.md": …}`
- **WHEN** Carole pushes it
- **THEN** the push is refused with `remote: git-acl: refusé : rh/.permissions : format : clé « files » non prise en charge au MVP, placez le fichier dans un sous-dossier avec inherit: false` ("key "files" not supported in the MVP, put the file in a subfolder with inherit: false")

#### Scenario: push_mode refused whatever its value
- **GIVEN** a `dev/.permissions` that contains `push_mode: direct`, then a `.org/admins.yaml` that contains `push_mode: pr`
- **WHEN** Alice pushes the first one, then Étienne the second one
- **THEN** both pushes are refused with the code `format` and the message `clé « push_mode » non prise en charge au MVP (tout push va directement sur main)` ("key "push_mode" not supported in the MVP (every push goes directly to main)")

#### Scenario: history_on_grant refused whatever its value
- **WHEN** Alice pushes a `dev/.permissions` that contains `history_on_grant: none`
- **THEN** the push is refused with the code `format` and the message `clé « history_on_grant » non prise en charge au MVP (rien d'antérieur à l'octroi n'est montré)` ("key "history_on_grant" not supported in the MVP (nothing prior to the grant is shown)")

### Requirement: Principals and roles
In `grants`, a key MUST be either an identifier, or `@all`, or `@` followed by a group that exists in the repository state produced by this commit. An identifier MUST match the regular expression `^[a-z0-9][a-z0-9._-]*$`: a lowercase letter or a digit, then lowercase letters, digits, dots, hyphens or underscores. A value MUST be `read`, `write` or `admin`. No explicit deny exists: removing an inherited right goes through `inherit: false`.

#### Scenario: non-existent group refused
- **GIVEN** no file `.org/groups/marketing.yaml`
- **WHEN** Carole pushes a `rh/.permissions` containing `"@marketing": read`
- **THEN** the push is refused with the code `format` and the message `groupe inconnu « marketing »` ("unknown group "marketing"")

#### Scenario: group created in an earlier commit of the same push
- **GIVEN** Étienne creates `.org/groups/marketing.yaml` in a first commit, then adds `"@marketing": read` in `dev/.permissions` in a second one
- **WHEN** he pushes both commits together
- **THEN** the format validation succeeds
- **AND** if the order of the two commits is reversed, the push is refused with the message `groupe inconnu « marketing »`

#### Scenario: deletion of a group still in use
- **GIVEN** `@rh-directors` is used in `rh/direction/.permissions`
- **WHEN** Étienne, super-admin (the only role that can modify `.org/`, and which reads the whole repository), pushes the deletion of `.org/groups/rh-directors.yaml`
- **THEN** the push is refused with the code `format` and the message `groupe « rh-directors » encore utilisé par rh/direction/.permissions` ("group "rh-directors" still used by rh/direction/.permissions")

#### Scenario: valid and invalid identifiers
- **WHEN** Alice pushes a `dev/.permissions` whose `grants` cites `alice`, `jean.dupont` and `agent-brain`
- **THEN** the format validation succeeds
- **AND** with `"Bob": write`, the push is refused with the code `format` and the message `principal invalide « Bob » (minuscules uniquement)` ("invalid principal "Bob" (lowercase only)"); `-alice` and `élodie` are refused likewise

#### Scenario: unknown role refused
- **WHEN** Alice pushes a `dev/.permissions` containing `"@dev": owner`
- **THEN** the push is refused with the code `format` and the message `rôle inconnu « owner » (read, write ou admin)` ("unknown role "owner" (read, write or admin)")

### Requirement: Built-in @all group
`@all` SHALL designate any authenticated human person of the organization, i.e. any person that the identity building block recognizes (`identite` capability), without a file. It MUST NOT include the agents declared in `.org/agents.yaml`. The file `.org/groups/all.yaml` MUST be refused, since this name is reserved.

#### Scenario: all.yaml refused
- **GIVEN** the current `.org/groups/all.yaml` file of `brain/`
- **WHEN** Étienne pushes it
- **THEN** the push is refused with the code `format` and the message `le groupe « all » est intégré, supprimez .org/groups/all.yaml` ("the "all" group is built in, delete .org/groups/all.yaml")

#### Scenario: new employee covered without modification
- **GIVEN** Zoé, `zoe@acme.test`, who arrived today, absent from all the files of `.org/`
- **WHEN** she clones with a valid token
- **THEN** she receives the rights granted to `@all`

### Requirement: .org/admins.yaml file
`.org/admins.yaml` SHALL accept exactly: `version` (integer, mandatory, only value `1`) and `admins` (list of identifiers, mandatory, at least one, without duplicates). An agent identifier (`agent-` prefix) MUST be refused in `admins`. The file MUST exist at the head of `main`.

#### Scenario: undetectable typo
- **GIVEN** Étienne replaces `etienne` with `etiene` by mistake, and antoine is no longer in the list
- **WHEN** he pushes this `.org/admins.yaml`
- **THEN** the format validation succeeds, since `etiene` is a valid identifier
- **AND** no real super-admin exists any more; the fix is made directly on GitHub by an administrator of the GitHub repository, according to the emergency procedure (`image-deployable` capability, requirement "Emergency procedure on the upstream repository")

#### Scenario: empty list refused
- **WHEN** Étienne pushes a `.org/admins.yaml` containing `admins: []`
- **THEN** the push is refused with the code `format` and the message `admins doit contenir au moins un identifiant` ("admins must contain at least one identifier")

#### Scenario: agent super-admin refused
- **WHEN** Étienne pushes a `.org/admins.yaml` whose `admins` contains `agent-brain`
- **THEN** the push is refused with the code `format` and the message `un agent ne peut pas être super-admin` ("an agent cannot be a super-admin")

### Requirement: Group files
A `.org/groups/<name>.yaml` file SHALL have a `<name>` matching the regular expression `^[a-z0-9][a-z0-9-]*$` (lowercase letters, digits, hyphens, no hyphen at the start), other than `all`, and accept exactly `version` (integer, mandatory, only value `1`) and `members` (list of identifiers, optional, default empty). The `owners` key MUST be refused: only super-admins modify `.org/`. Duplicates, nested groups (`@x`) and agents (`agent-` prefix) MUST be refused in `members`.

#### Scenario: valid group
- **GIVEN** `.org/groups/rh.yaml` containing `version: 1` and `members: [carole, claire]`
- **WHEN** Étienne pushes it
- **THEN** the format validation succeeds

#### Scenario: owners refused
- **WHEN** Étienne pushes the current `.org/groups/rh.yaml` of `brain/`, which contains `owners: [carole]`
- **THEN** the push is refused with the code `format` and the message `clé « owners » non prise en charge au MVP (seuls les super-admins modifient .org/)` ("key "owners" not supported in the MVP (only super-admins modify .org/)")

#### Scenario: nested group refused
- **WHEN** Étienne pushes a `.org/groups/rh.yaml` whose `members` contains `@rh-directors`
- **THEN** the push is refused with the code `format` and the message `groupe imbriqué interdit « @rh-directors »` ("nested group forbidden "@rh-directors"")

#### Scenario: agent member of a group refused
- **WHEN** Étienne pushes a `.org/groups/dev.yaml` whose `members` contains `agent-brain`
- **THEN** the push is refused with the code `format` and the message `un agent ne peut pas être membre d'un groupe (ses droits se donnent par son identifiant)` ("an agent cannot be a member of a group (its rights are given through its identifier)")

#### Scenario: invalid file name refused
- **WHEN** Étienne pushes `.org/groups/Direction RH.yaml` or `.org/groups/-rh.yaml`
- **THEN** the push is refused with the code `format` and the message `nom de groupe invalide` ("invalid group name"), whereas `.org/groups/rh-directors.yaml` is accepted

### Requirement: .org/agents.yaml file
`.org/agents.yaml` SHALL accept exactly `version` (integer, mandatory, only value `1`) and `agents` (map email → identifier, optional, default empty). An email MUST be in lowercase with a single `@`. An identifier MUST match the regular expression `^agent-[a-z0-9][a-z0-9._-]*$` (`agent-` then an ordinary identifier) and be unique. File absent: no agent. Its validity does not depend on the gateway's configuration.

#### Scenario: valid agent
- **GIVEN** `.org/agents.yaml` containing `agents: {"brain-reader@acme-ci.iam.gserviceaccount.com": agent-brain}`
- **WHEN** Étienne pushes it
- **THEN** the format validation succeeds

#### Scenario: identifier without prefix refused
- **WHEN** Étienne pushes a `.org/agents.yaml` that maps a service account to `alice`, then another one to `agent-`
- **THEN** both pushes are refused with the code `format` and the message `identifiant d'agent invalide « … » (préfixe agent- suivi d'un identifiant)` ("invalid agent identifier "…" (agent- prefix followed by an identifier)")

#### Scenario: validity independent of the issuer
- **GIVEN** the configured issuer is Google
- **WHEN** Étienne pushes a `.org/agents.yaml` that maps `robot@gmail.com` to `agent-robot`
- **THEN** the format validation succeeds; it is the token of this account that will be refused (`identite` capability)

### Requirement: Invalid permission files at the head of main
If an invalid permission file, including one of more than 64 KiB, is at the head of `main` (only possible outside the gateway, while the branch rule is lifted), the gateway MUST refuse every Git operation with HTTP code 503 (service unavailable), without serving anything. The message MUST be generic except for the super-admins of the last valid permissions state, who receive the file name and the reason. The fix follows the emergency procedure (`image-deployable` capability).

#### Scenario: broken file pushed directly on GitHub
- **GIVEN** while the branch rule was lifted, a super-admin pushed directly on GitHub a `rh/direction/.permissions` containing `files:`
- **WHEN** bob runs `git pull`
- **THEN** `git` fails with HTTP code 503 and the message `dépôt indisponible : droits en cours de correction, réessayez plus tard` ("repository unavailable: permissions being fixed, try again later"), without a file name
- **AND** Bob receives no object

#### Scenario: details reserved to the super-admins
- **GIVEN** the same state of `main`
- **WHEN** Étienne, super-admin, runs `git pull`
- **THEN** `git` fails with HTTP code 503 and the message `fichier de droits invalide à la tête de main : rh/direction/.permissions : clé « files » non prise en charge au MVP` ("invalid permission file at the head of main: rh/direction/.permissions: key "files" not supported in the MVP")

#### Scenario: file too big pushed directly on GitHub
- **GIVEN** while the branch rule was lifted, a super-admin pushed directly on GitHub a `.org/agents.yaml` of 70,000 bytes
- **WHEN** bob, then Étienne, run `git pull`
- **THEN** both fail with HTTP code 503; bob receives the generic message, without a file name
- **AND** Étienne receives `fichier de droits invalide à la tête de main : .org/agents.yaml : fichier de droits de 70000 octets, limite 65536 octets`
