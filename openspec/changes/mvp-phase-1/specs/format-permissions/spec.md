## Purpose

Définir la syntaxe exacte des fichiers de droits que la passerelle git-acl accepte au MVP (produit minimum utilisable) : `.org/admins.yaml`, `.org/groups/<nom>.yaml`, `.org/agents.yaml` et les fichiers `.permissions` de chaque dossier. C'est un sous-ensemble strict du format `version: 2` de `docs/permissions-spec.md`. Principe : tout ce que le MVP n'applique pas est refusé à la validation, jamais accepté puis ignoré.

Termes : YAML est le format texte de ces fichiers (clés et valeurs, indentation) ; le MVP suit sa version 1.2. Un « identifiant » est le nom court d'une personne ou d'un agent (`alice`, `agent-brain`). Un « principal » est ce à quoi on donne un droit : un identifiant, ou un groupe écrit `@nom`. Le « dépôt amont » est le dépôt GitHub qui fait foi ; « la tête de `main` » est son dernier commit sur la branche `main`. Un « super-admin » est un identifiant listé dans `.org/admins.yaml`. Une « expression régulière » est un motif qui décrit les textes acceptés ; chacune est accompagnée ici d'une phrase et d'exemples. Les exemples complets tirés de `brain/` sont dans `design.md`, section « Format des fichiers : exemples complets ».

Les refus au push suivent le format de la capacité `controle-push` (`remote: git-acl: refusé : <chemin> : <code> : <explication>`). Une erreur de format n'est signalée que sur un chemin que la personne a le droit d'écrire : sinon le refus est celui, unique, des écritures non autorisées (capacité `controle-push`).

## ADDED Requirements

### Requirement: Fichiers de droits reconnus
La passerelle SHALL traiter comme fichiers de droits exactement : `.org/admins.yaml`, `.org/groups/<nom>.yaml`, `.org/agents.yaml`, et tout fichier nommé exactement `.permissions` placé dans un dossier hors de `.org/`, y compris la racine. Tout autre fichier sous `.org/` (y compris un `.permissions`) MUST être refusé au push. Un fichier dont le nom vaut `.permissions` aux majuscules près sans être exactement `.permissions` MUST être refusé partout.

#### Scenario: fichier ordinaire sous .org refusé
- **GIVEN** Étienne, super-admin, a un clone de sa vue
- **WHEN** il pousse un commit qui crée `.org/notes.md`
- **THEN** le push est refusé avec `remote: git-acl: refusé : .org/notes.md : format : fichier non autorisé dans .org/`
- **AND** le dépôt amont n'est pas modifié

#### Scenario: variante de casse de .permissions refusée
- **WHEN** Alice, admin de `dev/`, pousse un fichier `dev/.Permissions`
- **THEN** le push est refusé avec `remote: git-acl: refusé : dev/.Permissions : format : nom réservé, seul .permissions (en minuscules) est accepté`
- **AND** la raison est que, sur un poste qui ne distingue pas les majuscules (macOS et Windows par défaut), ce fichier remplacerait le vrai `.permissions`
- **AND** c'est le seul motif signalé pour ce chemin, même si `dev/.permissions` existe (capacité `controle-push`, exigence « Un seul motif par chemin ») ; dans un dossier où la personne ne peut pas écrire, le seul motif est `non-autorise`

#### Scenario: .permissions à la racine reconnu
- **GIVEN** le fichier `/.permissions` de `brain/` migré
- **WHEN** la passerelle lit les droits à la tête de `main`
- **THEN** ce fichier est validé et ses `grants` s'appliquent à tout le dépôt hors `.org/`

### Requirement: Règles YAML communes
Chaque fichier de droits MUST être un document YAML 1.2 unique, encodé en UTF-8, de taille limitée (exigence « Taille d'un fichier de droits limitée »), dont la racine est un dictionnaire (clés → valeurs). Les ancres, alias et étiquettes YAML (mécanismes de renvoi et de typage) MUST être refusés, ainsi que les clés en double et toute clé non listée par ce format. Les commentaires `#` sont permis et sans effet.

#### Scenario: clé inconnue refusée
- **GIVEN** Carole, admin de `rh/`
- **WHEN** elle pousse un `rh/.permissions` qui contient `deny: {bob: read}`
- **THEN** le push est refusé avec `remote: git-acl: refusé : rh/.permissions : format : clé inconnue « deny »`

#### Scenario: clé en double refusée
- **GIVEN** un `dev/.permissions` qui contient deux fois la clé `grants`
- **WHEN** Alice, admin de `dev/`, le pousse
- **THEN** le push est refusé avec le code `format` et le message `clé en double « grants »`

#### Scenario: YAML illisible refusé
- **GIVEN** un `rh/.permissions` dont l'indentation est cassée
- **WHEN** Carole le pousse
- **THEN** le push est refusé avec le code `format`, le chemin `rh/.permissions` et le numéro de ligne de l'erreur

### Requirement: Taille d'un fichier de droits limitée
Un fichier de droits MUST mesurer au plus 64 Kio (kibioctets ; 1 Kio = 1 024 octets), soit 65 536 octets, mesurés sur son contenu tel qu'il est stocké dans Git, en octets. Au push, un fichier plus gros MUST être refusé avec le code `format` et l'explication `fichier de droits de <taille> octets, limite 65536 octets`, taille constatée écrite en chiffres sans séparateur, sans autre motif pour ce chemin. À la tête de `main`, c'est un fichier de droits invalide comme un autre.

#### Scenario: fichier de 65 536 octets accepté
- **GIVEN** un `.org/groups/dev.yaml` valide de 65 536 octets exactement (environ 4 000 membres)
- **WHEN** Étienne, super-admin, le pousse
- **THEN** la validation de format réussit

#### Scenario: fichier de 65 537 octets refusé
- **GIVEN** un `dev/.permissions` de 65 537 octets, par ailleurs valide
- **WHEN** Alice, admin de `dev/`, le pousse
- **THEN** le push est refusé avec une seule ligne pour ce chemin : `remote: git-acl: refusé : dev/.permissions : format : fichier de droits de 65537 octets, limite 65536 octets`
- **AND** le dépôt amont n'est pas modifié

#### Scenario: fichier trop gros dans un dossier non inscriptible
- **WHEN** claire, qui ne voit pas `rh/direction/`, pousse un `rh/direction/.permissions` de 70 000 octets
- **THEN** le push est refusé avec une seule ligne pour ce chemin, de code `non-autorise` (capacité `controle-push`, exigence « Un seul motif par chemin »), sans la taille ni la limite

### Requirement: Types stricts
Une clé présente MUST avoir une valeur du type attendu ; une valeur d'un autre type est refusée. Seuls `true` et `false` SHALL être des booléens : `yes`, `no`, `on`, `off` et leurs variantes MUST être refusés là où un booléen est attendu. Une clé suivie de rien (valeur nulle) MUST être refusée.

#### Scenario: booléen à l'ancienne refusé
- **WHEN** Carole pousse un `rh/direction/.permissions` contenant `inherit: no`
- **THEN** le push est refusé avec le code `format` et le message `inherit doit être true ou false`

#### Scenario: clé sans valeur refusée
- **WHEN** Alice pousse un `dev/.permissions` qui contient la ligne `grants:` suivie d'aucune entrée
- **THEN** le push est refusé avec le code `format` et le message `grants doit être un dictionnaire (écrire grants: {} pour n'en donner aucun)`

### Requirement: Champs d'un fichier .permissions
Un `.permissions` SHALL accepter exactement ces clés : `version` (entier, obligatoire, seule valeur `2`), `inherit` (booléen, facultatif, défaut `true`) et `grants` (dictionnaire principal → rôle, facultatif). `grants` absent ou égal à `{}` SHALL signifier que le dossier ne donne aucun droit propre : seuls l'héritage (si `inherit` vaut `true`) et les super-admins s'y appliquent.

#### Scenario: fichier minimal valide
- **GIVEN** le fichier `dev/.permissions` contenant `version: 2` et `grants: {"@dev": write, "alice": admin}`
- **WHEN** Alice le pousse
- **THEN** la validation de format réussit
- **AND** `inherit` vaut `true` puisqu'il est absent

#### Scenario: version absente ou différente de 2
- **GIVEN** un `rh/.permissions` sans clé `version`, puis un autre avec `version: 1`
- **WHEN** Carole pousse chacun d'eux
- **THEN** les deux pushs sont refusés avec le code `format` et le message `version doit valoir 2`

#### Scenario: dossier fermé sans droit propre
- **WHEN** Étienne pousse un `archives/.permissions` contenant `version: 2`, `inherit: false` et `grants: {}`
- **THEN** la validation de format réussit, et seuls les super-admins ont ensuite accès à `archives/`

### Requirement: Clés non prises en charge au MVP
Les clés `files` (droits par fichier), `push_mode` (passage obligé par une demande de fusion) et `history_on_grant` (historique complet à l'octroi) MUST être refusées dans tout fichier de droits, quelle que soit leur valeur, y compris `push_mode: direct` et `history_on_grant: none`. Le message SHALL dire pourquoi et, pour `files`, qu'un fichier à restreindre se place dans un sous-dossier dont le `.permissions` contient `inherit: false`.

#### Scenario: brain/rh/.permissions actuel refusé
- **GIVEN** le `rh/.permissions` actuel de `brain/`, qui contient `files: {"grille-salaires.md": …}`
- **WHEN** Carole le pousse
- **THEN** le push est refusé avec `remote: git-acl: refusé : rh/.permissions : format : clé « files » non prise en charge au MVP, placez le fichier dans un sous-dossier avec inherit: false`

#### Scenario: push_mode refusé quelle que soit sa valeur
- **GIVEN** un `dev/.permissions` qui contient `push_mode: direct`, puis un `.org/admins.yaml` qui contient `push_mode: pr`
- **WHEN** Alice pousse le premier, puis Étienne le second
- **THEN** les deux pushs sont refusés avec le code `format` et le message `clé « push_mode » non prise en charge au MVP (tout push va directement sur main)`

#### Scenario: history_on_grant refusé quelle que soit sa valeur
- **WHEN** Alice pousse un `dev/.permissions` qui contient `history_on_grant: none`
- **THEN** le push est refusé avec le code `format` et le message `clé « history_on_grant » non prise en charge au MVP (rien d'antérieur à l'octroi n'est montré)`

### Requirement: Principaux et rôles
Dans `grants`, une clé MUST être soit un identifiant, soit `@all`, soit `@` suivi d'un groupe qui existe dans l'état du dépôt produit par ce commit. Un identifiant MUST correspondre à l'expression régulière `^[a-z0-9][a-z0-9._-]*$` : une minuscule ou un chiffre, puis des minuscules, chiffres, points, tirets ou soulignés. Une valeur MUST être `read`, `write` ou `admin`. Aucune interdiction explicite n'existe : retirer un droit hérité passe par `inherit: false`.

#### Scenario: groupe inexistant refusé
- **GIVEN** aucun fichier `.org/groups/marketing.yaml`
- **WHEN** Carole pousse un `rh/.permissions` contenant `"@marketing": read`
- **THEN** le push est refusé avec le code `format` et le message `groupe inconnu « marketing »`

#### Scenario: groupe créé dans un commit antérieur du même push
- **GIVEN** Étienne crée `.org/groups/marketing.yaml` dans un premier commit, puis ajoute `"@marketing": read` dans `dev/.permissions` dans un second
- **WHEN** il pousse les deux commits ensemble
- **THEN** la validation de format réussit
- **AND** si l'ordre des deux commits est inversé, le push est refusé avec le message `groupe inconnu « marketing »`

#### Scenario: suppression d'un groupe encore utilisé
- **GIVEN** `@rh-directors` est utilisé dans `rh/direction/.permissions`
- **WHEN** Étienne, super-admin (seul rôle qui peut modifier `.org/`, et qui lit tout le dépôt), pousse la suppression de `.org/groups/rh-directors.yaml`
- **THEN** le push est refusé avec le code `format` et le message `groupe « rh-directors » encore utilisé par rh/direction/.permissions`

#### Scenario: identifiants valides et invalides
- **WHEN** Alice pousse un `dev/.permissions` dont `grants` cite `alice`, `jean.dupont` et `agent-brain`
- **THEN** la validation de format réussit
- **AND** avec `"Bob": write`, le push est refusé avec le code `format` et le message `principal invalide « Bob » (minuscules uniquement)` ; `-alice` et `élodie` sont refusés de même

#### Scenario: rôle inconnu refusé
- **WHEN** Alice pousse un `dev/.permissions` contenant `"@dev": owner`
- **THEN** le push est refusé avec le code `format` et le message `rôle inconnu « owner » (read, write ou admin)`

### Requirement: Groupe intégré @all
`@all` SHALL désigner toute personne humaine authentifiée de l'organisation, c'est-à-dire toute personne que reconnaît la brique d'identité (capacité `identite`), sans fichier. Il MUST NOT inclure les agents déclarés dans `.org/agents.yaml`. Le fichier `.org/groups/all.yaml` MUST être refusé, puisque ce nom est réservé.

#### Scenario: all.yaml refusé
- **GIVEN** le fichier `.org/groups/all.yaml` actuel de `brain/`
- **WHEN** Étienne le pousse
- **THEN** le push est refusé avec le code `format` et le message `le groupe « all » est intégré, supprimez .org/groups/all.yaml`

#### Scenario: nouvel employé couvert sans modification
- **GIVEN** Zoé, `zoe@acme.test`, arrivée ce jour, absente de tous les fichiers de `.org/`
- **WHEN** elle clone avec un jeton valide
- **THEN** elle reçoit les droits accordés à `@all`

### Requirement: Fichier .org/admins.yaml
`.org/admins.yaml` SHALL accepter exactement : `version` (entier, obligatoire, seule valeur `1`) et `admins` (liste d'identifiants, obligatoire, au moins un, sans doublon). Un identifiant d'agent (préfixe `agent-`) MUST être refusé dans `admins`. Le fichier MUST exister à la tête de `main`.

#### Scenario: faute de frappe non détectable
- **GIVEN** Étienne remplace par erreur `etienne` par `etiene`, et antoine n'est plus dans la liste
- **WHEN** il pousse ce `.org/admins.yaml`
- **THEN** la validation de format réussit, car `etiene` est un identifiant valide
- **AND** plus aucun super-admin réel n'existe ; la correction se fait directement sur GitHub par un administrateur du dépôt GitHub, selon la procédure de secours (capacité `image-deployable`, exigence « Procédure de secours sur le dépôt amont »)

#### Scenario: liste vide refusée
- **WHEN** Étienne pousse un `.org/admins.yaml` contenant `admins: []`
- **THEN** le push est refusé avec le code `format` et le message `admins doit contenir au moins un identifiant`

#### Scenario: agent super-admin refusé
- **WHEN** Étienne pousse un `.org/admins.yaml` dont `admins` contient `agent-brain`
- **THEN** le push est refusé avec le code `format` et le message `un agent ne peut pas être super-admin`

### Requirement: Fichiers de groupe
Un fichier `.org/groups/<nom>.yaml` SHALL avoir un `<nom>` conforme à l'expression régulière `^[a-z0-9][a-z0-9-]*$` (minuscules, chiffres, tirets, pas de tiret au début), autre que `all`, et accepter exactement `version` (entier, obligatoire, seule valeur `1`) et `members` (liste d'identifiants, facultative, défaut vide). La clé `owners` MUST être refusée : seuls les super-admins modifient `.org/`. Doublons, groupes imbriqués (`@x`) et agents (préfixe `agent-`) MUST être refusés dans `members`.

#### Scenario: groupe valide
- **GIVEN** `.org/groups/rh.yaml` contenant `version: 1` et `members: [carole, claire]`
- **WHEN** Étienne le pousse
- **THEN** la validation de format réussit

#### Scenario: propriétaires refusés
- **WHEN** Étienne pousse le `.org/groups/rh.yaml` actuel de `brain/`, qui contient `owners: [carole]`
- **THEN** le push est refusé avec le code `format` et le message `clé « owners » non prise en charge au MVP (seuls les super-admins modifient .org/)`

#### Scenario: groupe imbriqué refusé
- **WHEN** Étienne pousse un `.org/groups/rh.yaml` dont `members` contient `@rh-directors`
- **THEN** le push est refusé avec le code `format` et le message `groupe imbriqué interdit « @rh-directors »`

#### Scenario: agent membre d'un groupe refusé
- **WHEN** Étienne pousse un `.org/groups/dev.yaml` dont `members` contient `agent-brain`
- **THEN** le push est refusé avec le code `format` et le message `un agent ne peut pas être membre d'un groupe (ses droits se donnent par son identifiant)`

#### Scenario: nom de fichier invalide refusé
- **WHEN** Étienne pousse `.org/groups/Direction RH.yaml` ou `.org/groups/-rh.yaml`
- **THEN** le push est refusé avec le code `format` et le message `nom de groupe invalide`, alors que `.org/groups/rh-directors.yaml` est accepté

### Requirement: Fichier .org/agents.yaml
`.org/agents.yaml` SHALL accepter exactement `version` (entier, obligatoire, seule valeur `1`) et `agents` (dictionnaire email → identifiant, facultatif, défaut vide). Un email MUST être en minuscules avec un seul `@`. Un identifiant MUST correspondre à l'expression régulière `^agent-[a-z0-9][a-z0-9._-]*$` (`agent-` puis un identifiant ordinaire) et être unique. Fichier absent : aucun agent. Sa validité ne dépend pas de la configuration de la passerelle.

#### Scenario: agent valide
- **GIVEN** `.org/agents.yaml` contenant `agents: {"brain-reader@acme-ci.iam.gserviceaccount.com": agent-brain}`
- **WHEN** Étienne le pousse
- **THEN** la validation de format réussit

#### Scenario: identifiant sans préfixe refusé
- **WHEN** Étienne pousse un `.org/agents.yaml` qui associe un compte de service à `alice`, puis un autre à `agent-`
- **THEN** les deux pushs sont refusés avec le code `format` et le message `identifiant d'agent invalide « … » (préfixe agent- suivi d'un identifiant)`

#### Scenario: validité indépendante de l'émetteur
- **GIVEN** l'émetteur configuré est Google
- **WHEN** Étienne pousse un `.org/agents.yaml` qui associe `robot@gmail.com` à `agent-robot`
- **THEN** la validation de format réussit ; c'est le jeton de ce compte qui sera refusé (capacité `identite`)

### Requirement: Fichiers de droits invalides à la tête de main
Si un fichier de droits invalide, y compris de plus de 64 Kio, se trouve à la tête de `main` (seulement possible hors passerelle, pendant une levée de la règle de branche), la passerelle MUST refuser toute opération Git avec le code HTTP 503 (service indisponible), sans rien servir. Le message MUST être générique sauf pour les super-admins du dernier état valide des droits, qui reçoivent le nom du fichier et la raison. La correction suit la procédure de secours (capacité `image-deployable`).

#### Scenario: fichier cassé poussé directement sur GitHub
- **GIVEN** pendant une levée de la règle de branche, un super-admin a poussé directement sur GitHub un `rh/direction/.permissions` contenant `files:`
- **WHEN** bob lance `git pull`
- **THEN** `git` échoue avec le code HTTP 503 et le message `dépôt indisponible : droits en cours de correction, réessayez plus tard`, sans nom de fichier
- **AND** Bob ne reçoit aucun objet

#### Scenario: détail réservé aux super-admins
- **GIVEN** le même état de `main`
- **WHEN** Étienne, super-admin, lance `git pull`
- **THEN** `git` échoue avec le code HTTP 503 et le message `fichier de droits invalide à la tête de main : rh/direction/.permissions : clé « files » non prise en charge au MVP`

#### Scenario: fichier trop gros poussé directement sur GitHub
- **GIVEN** pendant une levée de la règle de branche, un super-admin a poussé directement sur GitHub un `.org/agents.yaml` de 70 000 octets
- **WHEN** bob, puis Étienne, lancent `git pull`
- **THEN** les deux échouent avec le code HTTP 503 ; bob reçoit le message générique, sans nom de fichier
- **AND** Étienne reçoit `fichier de droits invalide à la tête de main : .org/agents.yaml : fichier de droits de 70000 octets, limite 65536 octets`
