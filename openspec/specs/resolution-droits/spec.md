# resolution-droits — spécification

> **Spécification canonique** (source de vérité). Issue de `openspec/changes/mvp-phase-1/specs/resolution-droits/spec.md`, consolidée le 9 décembre 2026 avec les décisions de [`docs/adr/`](../../../docs/adr/README.md) (ADR-001) et la matrice des rôles de [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md), section 2.3. État d'implémentation : algorithme en place dans `server/crates/acl` (`resolve.rs`) ; `@all` y est encore un groupe à fichier, à remplacer par le groupe intégré.

## Purpose

Définir l'algorithme unique qui donne le rôle effectif d'une identité sur un chemin du dépôt, dans un état des droits donné, ainsi que les règles propres au dossier `.org/`, aux fichiers `.permissions` et à l'ensemble des lecteurs d'un chemin. Lecture (capacité `vue-filtree`) et écriture (capacité `controle-push`) utilisent toutes deux cet algorithme.

Termes : un « rôle » vaut `aucun`, `read` (lire), `write` (lire et modifier) ou `admin` (lire, modifier et changer les droits). A "super-admin" is a name whose entry in `.org/users.yaml` has `admin: true`. « Hériter » veut dire qu'un dossier reçoit les droits de ses dossiers parents. L'« état des droits » d'un commit est le contenu de tous ses fichiers de droits (`.org/` et les `.permissions`). Une « opération Git » est un `git clone`, `git fetch` (ou `git pull`) ou `git push` complet, que `git` réalise en plusieurs requêtes HTTP. Le « commit de base » d'un push est la tête de `main` du dépôt amont lue au début de la requête qui reçoit les commits poussés.

Jeu de référence : celui de `tests/e2e/SCENARIOS.md`, section 2. En résumé : super-admins `antoine` et `etienne` ; `@all` intégré ; groupes `dev` = {alice, bob, prestataire}, `rh` = {carole, claire}, `rh-directors` = {carole}, `managers` = {alice, julien} ; `/.permissions` donne `@all: read` ; `company-brain/` donne `@dev: write` ; `dev/` donne `@dev: write` et `alice: admin` ; `dev/archives/` donne `bob: read` ; `rh/` donne `@all: read`, `@rh: write`, `@rh-directors: admin` ; `rh/direction/` a `inherit: false` et donne `@rh-directors: admin` ; `rh/direction/annonce-publique/` a `inherit: false` et donne `@managers: read`, `@rh-directors: admin` ; `rh/archives/confidentiel/` a `inherit: false` et donne `@rh-directors: admin` ; `users/<nom>/` a `inherit: false` et donne `<nom>: admin` ; `juridique/` a `inherit: false` et donne `@managers: read`. `zoe` est authentifiée et ne figure dans aucun fichier.

## Requirements

### Requirement: Algorithme de résolution
Le rôle de l'identité U sur le chemin P dans un état des droits SHALL être calculé ainsi : si U est super-admin, `admin` ; sinon, avec D = P si P est un dossier, ou le dossier qui contient P, partir de `aucun` et parcourir chaque dossier de la racine jusqu'à D : s'il contient un `.permissions`, remettre à `aucun` quand `inherit` vaut `false`, puis garder le maximum avec les entrées de `grants` qui désignent U. En lecture seulement, une entrée `files:` historique (capacité `format-permissions`, compatibilité en lecture) s'applique ensuite au fichier qu'elle nomme.

#### Scenario: matrice de référence (SCENARIOS §2.3)
- **GIVEN** le jeu de référence à la tête de `main`
- **WHEN** la passerelle calcule les rôles
- **THEN** elle obtient exactement la matrice de `tests/e2e/SCENARIOS.md`, section 2.3 ; par exemple : bob → `read` sur `rh/`, `write` sur `dev/`, `aucun` sur `rh/direction/` ; claire → `write` sur `rh/` et `rh/archives/`, `aucun` sur `rh/direction/` et `rh/archives/confidentiel/` ; alice → `admin` sur `dev/` et `users/alice/`, `read` sur `rh/direction/annonce-publique/` et `juridique/`

#### Scenario: chemin d'un dossier qui n'existe pas encore (A03)
- **WHEN** la passerelle calcule le rôle de bob sur `dev/sprint-1/plan.md`, dossier absent
- **THEN** elle obtient `write`, hérité de `dev/.permissions`

### Requirement: Ordre des rôles et rôle le plus fort
Les rôles SHALL être ordonnés `aucun` < `read` < `write` < `admin`, chaque rôle comprenant les droits des rôles inférieurs. Quand plusieurs entrées désignent la même identité, au même niveau ou à des niveaux différents, le rôle le plus fort MUST l'emporter. Un niveau plus profond ne peut jamais réduire un rôle, sauf par `inherit: false`.

#### Scenario: plusieurs entrées au même niveau
- **WHEN** la passerelle calcule le rôle de claire, membre de `rh`, sur `rh/politique-rh.md` (`@all: read` et `@rh: write`)
- **THEN** elle obtient `write`

#### Scenario: un read plus profond ne retire pas un write (A04)
- **WHEN** la passerelle calcule le rôle de bob sur `dev/archives/2025.md` (`dev/archives/.permissions` donne `bob: read`, sans `inherit: false`)
- **THEN** elle obtient `write`, hérité de `dev/.permissions`

### Requirement: Aucun accès par défaut
Une identité qu'aucune entrée de `grants` ne désigne et qui n'est pas super-admin MUST avoir le rôle `aucun`.

#### Scenario: identité sans groupe sans @all à la racine (L03)
- **GIVEN** la variante sans `@all` à la racine (`/.permissions` avec `grants: {}`)
- **WHEN** la passerelle calcule le rôle de `fantome`, membre d'aucun groupe, sur n'importe quel chemin
- **THEN** elle obtient `aucun`

### Requirement: Coupure de l'héritage
Quand un `.permissions` contient `inherit: false`, les rôles hérités des dossiers parents MUST être ignorés pour ce dossier et ses sous-dossiers ; seuls ses propres `grants`, ceux de ses sous-dossiers et les super-admins s'appliquent. Modifier le `.permissions` d'un parent ne lève jamais cette coupure.

#### Scenario: dossier de la direction RH
- **WHEN** la passerelle calcule le rôle de claire (`write` sur `rh/`) sur `rh/direction/grille-salaires.md`
- **THEN** elle obtient `aucun`

#### Scenario: ré-inclusion dans un dossier fermé
- **WHEN** la passerelle calcule le rôle de julien sur `rh/direction/annonce-publique/communique.md`
- **THEN** elle obtient `read`, bien qu'il n'ait rien sur `rh/direction/`

#### Scenario: élargissement du parent sans effet
- **GIVEN** carole ajoute `"@managers": write` dans `rh/.permissions`
- **WHEN** la passerelle calcule ensuite le rôle de julien sur `rh/direction/grille-salaires.md`
- **THEN** elle obtient toujours `aucun`

### Requirement: Appartenance aux groupes
Une entrée `@g` SHALL désigner exactement les identifiants listés dans `members` de `.org/groups/g.yaml`. `@all` SHALL désigner toute identité authentifiée, sans fichier (capacité `format-permissions`, « Groupe intégré @all »). La comparaison des identifiants MUST être exacte.

#### Scenario: identité sans groupe couverte par @all (L09)
- **WHEN** la passerelle calcule le rôle de zoe sur `rh/politique-rh.md`
- **THEN** elle obtient `read`, accordé par `@all` dans `rh/.permissions`

### Requirement: Super-admins
A name with `admin: true` in `.org/users.yaml` SHALL avoir le rôle `admin` sur tout chemin hors `.org/`, y compris sous un dossier en `inherit: false`, et tous les droits sur `.org/`.

#### Scenario: super-admin dans un dossier coupé (A08)
- **GIVEN** antoine n'est cité dans aucun `.permissions`
- **WHEN** la passerelle calcule son rôle sur `juridique/statuts.md`
- **THEN** elle obtient `admin`

### Requirement: Droits sur les fichiers .permissions
Un fichier `D/.permissions` SHALL être lisible par toute identité qui a au moins `read` sur D, et par elle seule. Le créer, le modifier ou le supprimer MUST exiger le rôle `admin` sur D, calculé dans l'état des droits du commit de base.

#### Scenario: qui voit quel .permissions (L10)
- **WHEN** claire, carole et bob clonent
- **THEN** claire voit `rh/.permissions` mais jamais `rh/direction/.permissions` ; bob voit `users/bob/.permissions` mais jamais `users/alice/.permissions`

#### Scenario: suppression d'un .permissions (S08)
- **WHEN** bob (`write` sur `dev/`) pousse `git rm dev/.permissions`, puis carole (`admin` sur `rh/direction/`) pousse `git rm rh/direction/.permissions`
- **THEN** le premier push est refusé (`non-autorise`), le second accepté

### Requirement: Droits sur .org
Les `grants` des `.permissions` MUST NOT s'appliquer à `.org/`. `.org/` SHALL être lisible par une identité si et seulement si elle a au moins `read` sur la racine `/` ou est super-admin ; il MUST NOT être servi à une identité dont la vue est vide (HTTP 403, capacité `vue-filtree`). Dans la vue, il apparaît à partir du premier état des droits valide de l'historique. Seuls les super-admins MUST pouvoir créer, modifier ou supprimer un fichier sous `.org/`.

#### Scenario: membre qui modifie son propre groupe (M14a)
- **WHEN** carole ajoute `julien` dans `.org/groups/rh.yaml` et pousse
- **THEN** le push est refusé (`non-autorise`), bien qu'elle en soit membre

#### Scenario: identité sans accès à la racine (L08)
- **GIVEN** la variante sans `@all` à la racine
- **WHEN** `prestataire` clone
- **THEN** sa vue contient `company-brain/` et `dev/`, mais pas `.org/`

#### Scenario: identité sans groupe (L09)
- **WHEN** zoe clone le jeu principal
- **THEN** sa vue contient `.org/users.yaml` et tous les fichiers `.org/groups/*.yaml`

### Requirement: Dossier sans admin local
Un dossier dont aucun `.permissions` ne donne `admin` à quiconque SHALL être accepté, y compris en `inherit: false` : les super-admins l'administrent. La présence d'au moins un super-admin MUST rester garantie par le format de `.org/users.yaml` (at least one `admin: true` entry).

#### Scenario: dossier administré par les seuls super-admins
- **GIVEN** `juridique/.permissions` contient `inherit: false` et `"@managers": read`, sans aucun `admin`
- **WHEN** alice tente de modifier `juridique/.permissions`, puis antoine
- **THEN** alice est refusée (`non-autorise`), antoine est accepté

### Requirement: Ensemble des lecteurs d'un chemin
L'ensemble des lecteurs d'un chemin P dans un état des droits SHALL être le couple (A, S) : A est vrai si `@all` donne au moins `read` sur P par la chaîne d'héritage effective ; S est l'ensemble des identifiants qui ont au moins `read` sur P (membres des groupes cités, identifiants cités, super-admins), et S est vide quand A est vrai (tout le monde lit déjà). Deux chemins MUST avoir les mêmes lecteurs si et seulement si leurs couples sont égaux. Les lecteurs de `.org/` sont ceux de la racine `/`.

#### Scenario: lecteurs du jeu de référence
- **WHEN** la passerelle calcule l'ensemble des lecteurs
- **THEN** `dev/choix-tech.md` et `rh/politique-rh.md` ont tous deux (vrai, {})
- **AND** `rh/direction/grille-salaires.md` a (faux, {antoine, carole, etienne}) et `users/alice/notes.md` a (faux, {alice, antoine, etienne})

### Requirement: Lecteurs inclus dans ceux d'un autre chemin
Avec (A_P, S_P) et (A_Q, S_Q) les ensembles des lecteurs des chemins P et Q dans un même état des droits, les lecteurs de Q SHALL être inclus dans ceux de P si et seulement si : A_P est vrai, ou bien A_Q est faux et S_Q est inclus dans S_P. Ainsi toute identité qui lit Q lit aussi P.

#### Scenario: inclusions du jeu de référence (X04, X06)
- **WHEN** la passerelle compare les lecteurs
- **THEN** ceux de `rh/direction/note-interne.md` (faux, {antoine, carole, etienne}) sont inclus dans ceux de `rh/note-interne.md` (vrai, {}), mais pas l'inverse

### Requirement: Un seul état de référence par requête
Chaque requête HTTP d'une opération Git MUST lire la tête de `main` du dépôt amont et prendre toutes ses décisions de droits sur cet état : en lecture, elle clôt l'historique des états des droits ; pour la requête qui reçoit un push, c'est le commit de base, valable pour tous les commits poussés. Si la tête a changé entre deux requêtes d'une même opération, la requête qui ne correspond plus MUST être refusée ou servie à l'état annoncé (mémoire courte par identité, `server/README.md`), jamais avec des droits d'un autre état que celui du contenu servi.

#### Scenario: révocation effective à l'opération suivante (X14)
- **GIVEN** antoine retire carole de `.org/groups/rh-directors.yaml` par un push à travers la passerelle
- **WHEN** carole lance `git fetch` une seconde plus tard
- **THEN** la passerelle lit la nouvelle tête, calcule les droits sur cet état, et `rh/direction/` n'est plus dans sa vue

#### Scenario: on ne s'accorde pas un droit pour l'utiliser dans le même push (M11)
- **GIVEN** claire a `write` sur `rh/` au commit de base
- **WHEN** elle pousse un premier commit qui ajoute `"claire": admin` dans `rh/.permissions` et un second qui crée `rh/prive/.permissions`
- **THEN** le push entier est refusé avec `remote: git-acl: refusé : rh/.permissions : non-autorise : écriture non autorisée sur ce chemin`

### Requirement: Cache de droits indexé par la tête
Un cache de droits indexé par l'identifiant du commit de tête lu par la requête SHALL être permis, car il ne peut pas être périmé ; aucun autre cache de droits MUST exister (aucune durée de vie, aucun cache par utilisateur indépendant du commit).

#### Scenario: cache réutilisé pour la même tête
- **GIVEN** la passerelle a calculé les droits de bob sur la tête H1
- **WHEN** une nouvelle requête de bob lit encore H1
- **THEN** elle peut réutiliser ce calcul ; si elle lit H2, elle recalcule sur H2
