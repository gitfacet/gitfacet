# format-permissions — spécification

> **Spécification canonique** (source de vérité). Issue de `openspec/changes/mvp-phase-1/specs/format-permissions/spec.md`, consolidée le 9 décembre 2026 avec les décisions de [`docs/adr/`](../../../docs/adr/README.md) (ADR-001 : granularité dossier, `@all` intégré, agents hors périmètre) et les scénarios de [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md) (`M12`, `A15`, `S09`, `S10`, `M14`, `C08`). État d'implémentation : le parseur de `server/crates/acl` lit déjà les fichiers de droits ; la validation au push décrite ici est à construire avec le contrôle du push. `@all` intégré et le refus de `.org/groups/all.yaml` restent à brancher dans le code.

## Purpose

Définir la syntaxe exacte des fichiers de droits que la passerelle git-acl accepte : `.org/users.yaml`, `.org/groups/<nom>.yaml` et les fichiers `.permissions` de chaque dossier. Principe : tout ce que le MVP n'applique pas est refusé à la validation du push, jamais accepté puis ignoré. Seule exception, bornée : la compatibilité en lecture avec le format historique v2, pour le dépôt de démonstration existant `etdej/git-acl-demo`.

Termes : YAML est le format texte de ces fichiers (clés et valeurs, indentation) ; le MVP suit sa version 1.2. Un « identifiant » est le nom court d'une personne (`alice`). Un « principal » est ce à quoi on donne un droit : un identifiant, ou un groupe écrit `@nom`. Le « dépôt amont » est le dépôt Git qui fait foi (GitHub en production, dépôt local en conteneur dans le banc E2E) ; « la tête de `main` » est son dernier commit sur la branche `main`. A "super-admin" is a name whose entry in `.org/users.yaml` has `admin: true`. Une « expression régulière » est un motif qui décrit les textes acceptés ; chacune est accompagnée d'une phrase et d'exemples.

Les refus au push suivent le format de la capacité `controle-push` (`remote: git-acl: refusé : <chemin> : <code> : <explication>`). Une erreur de format n'est signalée que sur un chemin que la personne a le droit d'écrire : sinon le refus est celui, unique, des écritures non autorisées (priorité `non-autorise` > `format` > `lecteurs-differents`, capacité `controle-push`).

## Requirements

### Requirement: Fichiers de droits reconnus
La passerelle SHALL traiter comme fichiers de droits exactement : l'annuaire obligatoire `.org/users.yaml` (ADR-011, ADR-012), `.org/groups/<nom>.yaml`, et tout fichier nommé exactement `.permissions` placé dans un dossier hors de `.org/`, y compris la racine. Tout autre fichier sous `.org/` (y compris un `.permissions`, `.org/agents.yaml`, les agents étant hors périmètre, et l'ancien `.org/admins.yaml`) MUST être refusé au push ; supprimer un ancien `.org/admins.yaml` est accepté. Un fichier dont le nom vaut `.permissions` aux majuscules près sans être exactement `.permissions` MUST être refusé partout.

#### Scenario: fichier ordinaire sous .org refusé
- **GIVEN** etienne, super-admin, a un clone de sa vue
- **WHEN** il pousse un commit qui crée `.org/notes.md` ou `.org/agents.yaml`
- **THEN** le push est refusé avec `remote: git-acl: refusé : <chemin> : format : fichier non autorisé dans .org/`
- **AND** le dépôt amont n'est pas modifié

#### Scenario: variante de casse de .permissions refusée (C08)
- **WHEN** alice, admin de `dev/`, pousse un fichier `dev/.Permissions`
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/.Permissions : format : nom réservé, seul .permissions (en minuscules) est accepté`
- **AND** dans un dossier où la personne ne peut pas écrire (`rh/direction/.Permissions` poussé par claire), le seul motif est `non-autorise`

#### Scenario: .permissions à la racine reconnu
- **GIVEN** le fichier `/.permissions` du jeu de référence (`@all: read`)
- **WHEN** la passerelle lit les droits à la tête de `main`
- **THEN** ce fichier est validé et ses `grants` s'appliquent à tout le dépôt hors `.org/`

### Requirement: Règles YAML communes
Chaque fichier de droits MUST être un document YAML 1.2 unique, encodé en UTF-8, de taille limitée (exigence « Taille d'un fichier de droits limitée »), dont la racine est un dictionnaire (clés → valeurs). Les ancres, alias et étiquettes YAML (mécanismes de renvoi et de typage) MUST être refusés, ainsi que les clés en double et toute clé non listée par ce format. Les commentaires `#` sont permis et sans effet.

#### Scenario: clé inconnue refusée (M12b)
- **WHEN** alice, admin de `dev/`, pousse un `dev/.permissions` qui contient `foo: bar`
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/.permissions : format : clé inconnue « foo »`

#### Scenario: YAML illisible refusé (M12a)
- **WHEN** alice pousse un `dev/.permissions` dont l'indentation est cassée
- **THEN** le push est refusé avec le code `format`, le chemin `dev/.permissions` et le numéro de ligne de l'erreur
- **AND** le service reste sain (`/ready` = 200)

### Requirement: Taille d'un fichier de droits limitée
Un fichier de droits MUST mesurer au plus 64 Kio (65 536 octets ; 1 Kio = 1 024 octets), mesurés sur son contenu tel qu'il est stocké dans Git. Au push, un fichier plus gros MUST être refusé avec le code `format` et l'explication `fichier de droits de <taille> octets, limite 65536 octets`. À la tête de `main`, c'est un fichier de droits invalide comme un autre.

#### Scenario: fichier de 65 537 octets refusé (M12f)
- **WHEN** alice, admin de `dev/`, pousse un `dev/.permissions` de 65 537 octets, par ailleurs valide
- **THEN** le push est refusé avec une seule ligne : `remote: git-acl: refusé : dev/.permissions : format : fichier de droits de 65537 octets, limite 65536 octets`

#### Scenario: fichier trop gros dans un dossier non inscriptible
- **WHEN** claire, qui ne voit pas `rh/direction/`, pousse un `rh/direction/.permissions` de 70 000 octets
- **THEN** le push est refusé avec une seule ligne, de code `non-autorise`, sans la taille ni la limite

### Requirement: Types stricts
Une clé présente MUST avoir une valeur du type attendu. Seuls `true` et `false` SHALL être des booléens : `yes`, `no`, `on`, `off` et leurs variantes MUST être refusés là où un booléen est attendu. Une clé suivie de rien (valeur nulle) MUST être refusée.

#### Scenario: booléen à l'ancienne refusé
- **WHEN** carole pousse un `rh/direction/.permissions` contenant `inherit: no`
- **THEN** le push est refusé avec le code `format` et le message `inherit doit être true ou false`

#### Scenario: clé sans valeur refusée
- **WHEN** alice pousse un `dev/.permissions` qui contient la ligne `grants:` suivie d'aucune entrée
- **THEN** le push est refusé avec le code `format` et le message `grants doit être un dictionnaire (écrire grants: {} pour n'en donner aucun)`

### Requirement: Champs d'un fichier .permissions
Un `.permissions` SHALL accepter exactement ces clés : `version` (entier, obligatoire, seule valeur `2`), `inherit` (booléen, facultatif, défaut `true`) et `grants` (dictionnaire principal → rôle, facultatif). `grants` absent ou égal à `{}` SHALL signifier que le dossier ne donne aucun droit propre : seuls l'héritage (si `inherit` vaut `true`) et les super-admins s'y appliquent. Les droits portent sur un dossier entier (granularité dossier, ADR-001) ; pour restreindre un fichier, on le place dans un sous-dossier dont le `.permissions` contient `inherit: false`.

#### Scenario: fichier minimal valide
- **GIVEN** le fichier `dev/.permissions` contenant `version: 2` et `grants: {"@dev": write, "alice": admin}`
- **WHEN** alice le pousse
- **THEN** la validation de format réussit, et `inherit` vaut `true` puisqu'il est absent

#### Scenario: version absente ou différente de 2
- **WHEN** carole pousse un `rh/.permissions` sans clé `version`, puis un autre avec `version: 1`
- **THEN** les deux pushs sont refusés avec le code `format` et le message `version doit valoir 2`

#### Scenario: dossier fermé sans droit propre
- **WHEN** etienne pousse un `archives/.permissions` contenant `version: 2`, `inherit: false` et `grants: {}`
- **THEN** la validation de format réussit, et seuls les super-admins ont ensuite accès à `archives/`

### Requirement: Clés non prises en charge au push
Les clés `files` (droits par fichier), `push_mode` (passage obligé par une demande de fusion), `history_on_grant` (historique complet à l'octroi) et `owners` (propriétaires de groupe) MUST être refusées au push dans tout fichier de droits, quelle que soit leur valeur, y compris `push_mode: direct` et `history_on_grant: none`. Le message SHALL dire pourquoi et, pour `files`, qu'un fichier à restreindre se place dans un sous-dossier dont le `.permissions` contient `inherit: false`.

#### Scenario: files refusé (M12c)
- **WHEN** alice, admin de `dev/`, pousse un `dev/.permissions` qui contient `files: {"choix-tech.md": {grants: {"@managers": read}}}`
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/.permissions : format : clé « files » non prise en charge, placez le fichier dans un sous-dossier avec inherit: false`

#### Scenario: push_mode refusé quelle que soit sa valeur
- **WHEN** alice pousse un `dev/.permissions` qui contient `push_mode: direct`, puis etienne un `.org/groups/dev.yaml` qui contient `push_mode: pr`
- **THEN** les deux pushs sont refusés avec le code `format` et le message `clé « push_mode » non prise en charge (tout push va directement sur main)`

#### Scenario: history_on_grant refusé quelle que soit sa valeur
- **WHEN** alice pousse un `dev/.permissions` qui contient `history_on_grant: none`
- **THEN** le push est refusé avec le code `format` et le message `clé « history_on_grant » non prise en charge (rien d'antérieur à l'octroi n'est montré)`

### Requirement: Compatibilité en lecture avec le format v2 historique
En lecture seulement (clone, fetch), la passerelle SHALL accepter les fichiers de droits au format v2 historique (`docs/archive/permissions-spec.md`) tels qu'ils existent dans le dépôt de démonstration `etdej/git-acl-demo` : entrées `files:` appliquées selon leur sémantique historique (restriction ou élargissement d'un fichier enfant direct), clés `push_mode`, `history_on_grant` et `owners` lues sans effet, `version: 1` accepté. Un tel état n'est donc pas un « fichier de droits invalide » en lecture. Cette tolérance MUST NOT s'étendre au push : tout commit poussé qui ajoute ou modifie un fichier de droits est validé au format de cette capacité. Elle SHALL être retirée quand le dépôt de démonstration aura été migré.

#### Scenario: dépôt de démonstration servi
- **GIVEN** `etdej/git-acl-demo`, dont un `.permissions` contient `files:`
- **WHEN** claire clone à travers la passerelle (banc `tests/e2e/`, scénario 13)
- **THEN** sa vue est servie selon la sémantique historique, sans réponse 503

#### Scenario: modification d'un fichier historique au push
- **GIVEN** le même dépôt
- **WHEN** un admin du dossier pousse une modification de ce `.permissions` qui garde `files:`
- **THEN** le push est refusé avec le code `format` (exigence « Clés non prises en charge au push »)

### Requirement: Directory of people (.org/users.yaml)
The directory is required: it MUST exist at the head of `main`, and a state of the rules without it is invalid (requirement "Fichiers de droits invalides à la tête de main"). It SHALL have the form `version: 2` then `users:`, a map name → entry. An entry has the keys `admin` (boolean, optional, default `false`: `true` makes the name a super-admin), `iss` (OIDC issuer, optional: absent, any issuer accepted by the gateway), `sub` (`sub` claim at the issuer) and `email` (verified email, for a pending link), and at least `sub` or `email`. Any other key MUST be refused. At least one entry MUST have `admin: true`. A name MUST follow the rule for names (lowercase, no `agent-` prefix). Two entries MUST NOT share the same (`iss`, `sub`) pair or the same email (case ignored). Every person cited by a group or a `grants` key MUST be declared, `agent-…` names excepted. Only a super-admin writes the directory, like all of `.org/`. A directory error MUST be a push refusal (code `format`), since the pushed head would otherwise make the repository unavailable. There is no `.org/admins.yaml` any more (ADR-012): a leftover one grants nothing.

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

### Requirement: Principaux et rôles
Dans `grants`, une clé MUST être soit un identifiant, soit `@all`, soit `@` suivi d'un groupe qui existe dans l'état du dépôt produit par ce commit. Un identifiant MUST correspondre à l'expression régulière `^[a-z0-9][a-z0-9._-]*$` (une minuscule ou un chiffre, puis des minuscules, chiffres, points, tirets ou soulignés : `alice` et `jean.dupont` valides, `Bob`, `-alice` et `élodie` invalides) et MUST NOT commencer par `agent-`, préfixe réservé aux futurs comptes d'agents (hors périmètre, ADR-001). Une valeur MUST être `read`, `write` ou `admin`. Aucune interdiction explicite n'existe : retirer un droit hérité passe par `inherit: false`.

#### Scenario: groupe inexistant refusé (M12e)
- **WHEN** alice pousse un `dev/.permissions` contenant `"@fantome": read`
- **THEN** le push est refusé avec le code `format` et le message `groupe inconnu « fantome »`

#### Scenario: groupe créé dans un commit antérieur du même push
- **GIVEN** etienne crée `.org/groups/marketing.yaml` dans un premier commit, puis ajoute `"@marketing": read` dans `dev/.permissions` dans un second
- **WHEN** il pousse les deux commits ensemble
- **THEN** la validation de format réussit ; dans l'ordre inverse, le push est refusé avec `groupe inconnu « marketing »`

#### Scenario: suppression d'un groupe encore utilisé (S10)
- **WHEN** etienne, super-admin, pousse la suppression de `.org/groups/dev.yaml`, encore cité par `dev/.permissions`
- **THEN** le push est refusé avec le code `format` et le message `groupe « dev » encore utilisé par dev/.permissions`

#### Scenario: identifiants invalides
- **WHEN** alice pousse un `dev/.permissions` dont `grants` cite `"Bob": write`, puis un autre qui cite `"agent-ci": read`
- **THEN** les deux pushs sont refusés avec le code `format` et un message `principal invalide « … »`

#### Scenario: rôle inconnu refusé (M12d)
- **WHEN** alice pousse un `dev/.permissions` contenant `"@dev": owner`
- **THEN** le push est refusé avec le code `format` et le message `rôle inconnu « owner » (read, write ou admin)`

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

### Requirement: Groupe intégré @all
`@all` SHALL désigner toute identité authentifiée par la brique d'identité (capacité `identite`), sans fichier et sans liste à tenir à jour. Le fichier `.org/groups/all.yaml` MUST être refusé au push, puisque ce nom est réservé. En lecture (compatibilité, exigence ci-dessus), un `.org/groups/all.yaml` historique SHALL être ignoré : `@all` reste intégré.

#### Scenario: all.yaml refusé (A15c)
- **WHEN** antoine, super-admin, pousse un commit qui crée `.org/groups/all.yaml`
- **THEN** le push est refusé avec le code `format` et le message `le groupe « all » est intégré, supprimez .org/groups/all.yaml`

#### Scenario: nouvel employé couvert sans modification (L09)
- **GIVEN** zoe, authentifiée, absente de tous les fichiers de `.org/`
- **WHEN** elle clone
- **THEN** elle reçoit les droits accordés à `@all`

### Requirement: Fichiers de groupe
Un fichier `.org/groups/<nom>.yaml` SHALL avoir un `<nom>` conforme à `^[a-z0-9][a-z0-9-]*$` (minuscules, chiffres, tirets, pas de tiret au début), autre que `all`, et accepter exactement `version` (entier, obligatoire, seule valeur `1`) et `members` (liste d'identifiants, facultative, défaut vide). La clé `owners` MUST être refusée : seuls les super-admins modifient `.org/`. Doublons et groupes imbriqués (`@x`) MUST être refusés dans `members`.

#### Scenario: groupe valide
- **WHEN** etienne pousse `.org/groups/rh.yaml` contenant `version: 1` et `members: [carole, claire]`
- **THEN** la validation de format réussit

#### Scenario: propriétaires refusés
- **WHEN** etienne pousse un `.org/groups/rh.yaml` qui contient `owners: [carole]`
- **THEN** le push est refusé avec le code `format` et le message `clé « owners » non prise en charge (seuls les super-admins modifient .org/)`

#### Scenario: groupe imbriqué refusé
- **WHEN** etienne pousse un `.org/groups/rh.yaml` dont `members` contient `@rh-directors`
- **THEN** le push est refusé avec le code `format` et le message `groupe imbriqué interdit « @rh-directors »`

#### Scenario: nom de fichier invalide refusé
- **WHEN** etienne pousse `.org/groups/Direction RH.yaml` ou `.org/groups/-rh.yaml`
- **THEN** le push est refusé avec le code `format` et le message `nom de groupe invalide`, alors que `.org/groups/rh-directors.yaml` est accepté

### Requirement: Fichiers de droits invalides à la tête de main
Si un fichier de droits invalide (hors compatibilité en lecture), y compris de plus de 64 Kio, se trouve à la tête de `main` (seulement possible hors passerelle, pendant une levée de la règle de branche ou par injection directe dans l'amont du banc), la passerelle MUST refuser toute opération Git avec le code HTTP 503, sans rien servir, et `GET /ready` MUST répondre 503. Le message MUST être générique sauf pour les super-admins du dernier état valide des droits, qui reçoivent le nom du fichier et la raison. Le service SHALL reprendre seul, sans redémarrage, dès qu'un commit corrige le fichier.

#### Scenario: fichier cassé injecté dans l'amont (L14)
- **GIVEN** un `dev/.permissions` au YAML cassé est écrit directement dans l'amont
- **WHEN** bob, puis antoine, lancent `git fetch`
- **THEN** les deux reçoivent HTTP 503 ; bob reçoit `dépôt indisponible : droits en cours de correction, réessayez plus tard`, sans nom de fichier
- **AND** après la correction dans l'amont, le `git fetch` suivant réussit sans redémarrage de la passerelle
