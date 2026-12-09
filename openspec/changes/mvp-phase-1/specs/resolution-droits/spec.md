## Purpose

Définir l'algorithme unique qui donne le rôle effectif d'une identité (personne ou agent) sur un chemin du dépôt, dans un état des droits donné, ainsi que les règles propres au dossier `.org/`, aux fichiers `.permissions` et à l'ensemble des lecteurs d'un chemin. Lecture (capacité `vue-filtree`) et écriture (capacité `controle-push`) utilisent toutes deux cet algorithme.

Termes : un « rôle » vaut `aucun`, `read` (lire), `write` (lire et modifier) ou `admin` (lire, modifier et changer les droits). Un « super-admin » est un identifiant listé dans `.org/admins.yaml`. « Hériter » veut dire qu'un dossier reçoit les droits de ses dossiers parents. L'« état des droits » d'un commit est le contenu de tous ses fichiers de droits (`.org/` et les `.permissions`). Une « opération Git » est un `git clone`, `git fetch` (ou `git pull`) ou `git push` complet, que `git` réalise en plusieurs requêtes HTTP (par exemple l'annonce des références, puis la demande ou l'envoi des objets). Le « commit de base » d'un push est la tête de `main` du dépôt amont (le dépôt GitHub qui fait foi) lue au début de la requête qui reçoit les commits poussés.

Jeu de référence des scénarios : `brain/` migré au format MVP, décrit en entier dans `design.md` (section « Format des fichiers : exemples complets »). En résumé : super-admins `antoine` et `etienne` ; groupes `dev` = {alice, bob}, `rh` = {carole, claire}, `rh-directors` = {carole}, `managers` = {alice, julien} ; agent `agent-brain` ; `/.permissions` donne `@all: read` ; `company-brain/` donne `@dev: write` et `agent-brain: read` ; `dev/` donne `@dev: write` et `alice: admin` ; `rh/` donne `@all: read`, `@rh: write`, `@rh-directors: admin` ; `rh/direction/` (qui contient `grille-salaires.md`) a `inherit: false` et donne `@rh-directors: admin`. Zoé (`zoe`) est une employée du domaine qui ne figure dans aucun fichier.

## ADDED Requirements

### Requirement: Algorithme de résolution
Le rôle de l'identité U sur le chemin P dans un état des droits SHALL être calculé ainsi : si U est super-admin, `admin` ; sinon, avec D = P si P est un dossier, ou le dossier qui contient P, partir de `aucun` et parcourir chaque dossier de la racine jusqu'à D : s'il contient un `.permissions`, remettre à `aucun` quand `inherit` vaut `false`, puis garder le maximum avec les entrées de `grants` qui désignent U.

#### Scenario: rôles des personnes de brain sur les dossiers
- **GIVEN** `brain/` migré, à la tête de `main`
- **WHEN** la passerelle calcule les rôles
- **THEN** elle obtient : bob → `read` sur `rh/politique-rh.md`, `write` sur `dev/choix-tech.md`, `aucun` sur `rh/direction/grille-salaires.md`
- **AND** claire → `write` sur `rh/`, `aucun` sur `rh/direction/` ; carole → `admin` sur `rh/` et sur `rh/direction/`
- **AND** alice → `admin` sur `dev/`, `write` sur `company-brain/`, `read` sur `rh/` ; julien et zoé → `read` partout sauf `aucun` sur `rh/direction/`

#### Scenario: chemin d'un dossier qui n'existe pas encore
- **GIVEN** le dossier `dev/notes/` n'existe pas
- **WHEN** la passerelle calcule le rôle de bob sur `dev/notes/idee.md`
- **THEN** elle obtient `write`, hérité de `dev/.permissions`

### Requirement: Ordre des rôles et rôle le plus fort
Les rôles SHALL être ordonnés `aucun` < `read` < `write` < `admin`, chaque rôle comprenant les droits des rôles inférieurs. Quand plusieurs entrées désignent la même identité, au même niveau ou à des niveaux différents, le rôle le plus fort MUST l'emporter. Un niveau plus profond ne peut jamais réduire un rôle, sauf par `inherit: false`.

#### Scenario: plusieurs entrées au même niveau
- **GIVEN** `rh/.permissions` donne `@all: read` et `@rh: write`
- **WHEN** la passerelle calcule le rôle de claire, membre de `rh`, sur `rh/politique-rh.md`
- **THEN** elle obtient `write`

#### Scenario: un read plus profond ne retire pas un write
- **GIVEN** un fichier `dev/archives/.permissions` qui donne `bob: read`, sans `inherit: false`
- **WHEN** la passerelle calcule le rôle de bob sur `dev/archives/2025.md`
- **THEN** elle obtient `write`, hérité de `dev/.permissions`

### Requirement: Aucun accès par défaut
Une identité qu'aucune entrée de `grants` ne désigne et qui n'est pas super-admin MUST avoir le rôle `aucun`. Un dépôt sans aucun `.permissions` ne donne donc accès qu'aux super-admins et, pour les humains, à `.org/`.

#### Scenario: agent sans droit
- **GIVEN** un agent `agent-ci` déclaré dans `.org/agents.yaml` et cité dans aucun `grants`
- **WHEN** la passerelle calcule son rôle sur `company-brain/SKILL.md`
- **THEN** elle obtient `aucun`

### Requirement: Coupure de l'héritage
Quand un `.permissions` contient `inherit: false`, les rôles hérités des dossiers parents MUST être ignorés pour ce dossier et ses sous-dossiers ; seuls ses propres `grants`, ceux de ses sous-dossiers et les super-admins s'appliquent. Modifier le `.permissions` d'un parent ne lève jamais cette coupure.

#### Scenario: dossier de la direction RH
- **GIVEN** `rh/direction/.permissions` contient `inherit: false` et `"@rh-directors": admin`
- **WHEN** la passerelle calcule le rôle de claire, membre de `rh` (`write` sur `rh/`), sur `rh/direction/grille-salaires.md`
- **THEN** elle obtient `aucun`

#### Scenario: élargissement du parent sans effet
- **GIVEN** Carole ajoute `"@managers": write` dans `rh/.permissions`
- **WHEN** la passerelle calcule ensuite le rôle de julien sur `rh/direction/grille-salaires.md`
- **THEN** elle obtient toujours `aucun`

### Requirement: Appartenance aux groupes
Une entrée `@g` SHALL désigner exactement les identifiants listés dans `members` de `.org/groups/g.yaml`. `@all` SHALL désigner toute personne humaine authentifiée (capacité `identite`), jamais un agent. Un agent n'est membre d'aucun groupe et reçoit ses droits par son identifiant. La comparaison des identifiants MUST être exacte.

#### Scenario: agent jamais couvert par @all
- **GIVEN** `/.permissions` donne `@all: read`
- **WHEN** la passerelle calcule le rôle de `agent-brain` sur `dev/choix-tech.md`
- **THEN** elle obtient `aucun`
- **AND** sur `company-brain/SKILL.md` elle obtient `read`, accordé nommément

### Requirement: Super-admins
Un identifiant listé dans `.org/admins.yaml` SHALL avoir le rôle `admin` sur tout chemin hors `.org/`, y compris sous un dossier en `inherit: false`, et tous les droits sur `.org/`. Seule une personne humaine peut être super-admin.

#### Scenario: super-admin dans un dossier coupé
- **GIVEN** antoine est dans `.org/admins.yaml` et n'est cité dans aucun `.permissions`
- **WHEN** la passerelle calcule son rôle sur `rh/direction/grille-salaires.md`
- **THEN** elle obtient `admin`

### Requirement: Droits sur les fichiers .permissions
Un fichier `D/.permissions` SHALL être lisible par toute identité qui a au moins `read` sur D, et par elle seule. Le créer, le modifier ou le supprimer MUST exiger le rôle `admin` sur D, calculé dans l'état des droits du commit de base.

#### Scenario: qui voit quel .permissions
- **GIVEN** `brain/` migré
- **WHEN** bob et claire clonent
- **THEN** leurs vues contiennent `/.permissions`, `rh/.permissions` et `dev/.permissions`
- **AND** aucune ne contient `rh/direction/.permissions`, que carole, antoine et etienne voient

### Requirement: Droits sur .org
Les `grants` des `.permissions` MUST NOT s'appliquer à `.org/`. Dans tout état des droits valide, `.org/` SHALL être lisible par toute personne humaine authentifiée, et jamais par un agent ; dans la vue, il apparaît donc à partir du premier état des droits valide de l'historique, pas avant (capacité `vue-filtree`). Seuls les super-admins MUST pouvoir créer, modifier ou supprimer un fichier sous `.org/`.

#### Scenario: membre qui modifie son propre groupe
- **WHEN** la passerelle calcule les droits de carole sur `.org/groups/rh.yaml`
- **THEN** elle peut le lire mais pas le modifier, bien qu'elle en soit membre

#### Scenario: agent sans accès à .org
- **WHEN** `agent-brain` clone
- **THEN** sa vue ne contient pas `.org/`

#### Scenario: employé sans groupe
- **WHEN** zoé clone
- **THEN** sa vue contient `.org/admins.yaml`, `.org/agents.yaml` et tous les fichiers `.org/groups/*.yaml`

### Requirement: Dossier sans admin local
Un dossier dont aucun `.permissions` ne donne `admin` à quiconque SHALL être accepté, y compris en `inherit: false` : les super-admins l'administrent. La présence d'au moins un super-admin MUST rester garantie par le format de `.org/admins.yaml`.

#### Scenario: document administré par les seuls super-admins
- **GIVEN** un `juridique/.permissions` contenant `inherit: false` et `"@managers": read`, sans aucun `admin`
- **WHEN** Étienne le pousse
- **THEN** le push est accepté
- **AND** seuls antoine et etienne peuvent ensuite modifier `juridique/.permissions`

### Requirement: Ensemble des lecteurs d'un chemin
L'ensemble des lecteurs d'un chemin P dans un état des droits SHALL être le couple (A, S) : A est vrai si `@all` donne au moins `read` sur P par la chaîne d'héritage effective ; S est l'ensemble des identifiants qui ont au moins `read` sur P (membres des groupes cités, identifiants cités, super-admins), réduit aux seuls agents quand A est vrai. Deux chemins MUST avoir les mêmes lecteurs si et seulement si leurs couples sont égaux. Pour `.org/`, A est vrai et S est vide.

#### Scenario: lecteurs des dossiers de brain
- **GIVEN** `brain/` migré
- **WHEN** la passerelle calcule l'ensemble des lecteurs
- **THEN** `dev/choix-tech.md`, `rh/politique-rh.md` et `.org/groups/rh.yaml` ont tous (vrai, {})
- **AND** `company-brain/SKILL.md` a (vrai, {agent-brain}) et `rh/direction/grille-salaires.md` a (faux, {antoine, carole, etienne})

### Requirement: Lecteurs inclus dans ceux d'un autre chemin
Avec (A_P, S_P) et (A_Q, S_Q) les ensembles des lecteurs des chemins P et Q dans un même état des droits, les lecteurs de Q SHALL être inclus dans ceux de P si et seulement si : A_Q vrai implique A_P vrai, et chaque identifiant de S_Q est dans S_P ou, quand A_P est vrai, est une personne humaine (identifiant sans préfixe `agent-`). Ainsi toute identité qui lit Q lit aussi P. Deux chemins aux mêmes lecteurs ont chacun des lecteurs inclus dans ceux de l'autre.

#### Scenario: inclusions dans brain
- **GIVEN** `brain/` migré
- **WHEN** la passerelle compare les lecteurs
- **THEN** ceux de `rh/direction/grille-salaires.md` (faux, {antoine, carole, etienne}) sont inclus dans ceux de `rh/politique-rh.md` (vrai, {})
- **AND** ceux de `rh/politique-rh.md` (vrai, {}) sont inclus dans ceux de `company-brain/SKILL.md` (vrai, {agent-brain}), mais pas l'inverse, car `agent-brain` ne lit pas `rh/`

### Requirement: Un seul état de référence par requête
Chaque requête HTTP d'une opération Git MUST lire la tête de `main` du dépôt amont et prendre toutes ses décisions de droits sur cet état : en lecture, elle clôt l'historique des états des droits ; pour la requête qui reçoit un push, c'est le commit de base, valable pour tous les commits poussés. La passerelle ne garde rien entre deux requêtes : si la tête a changé entre deux requêtes d'une même opération, la requête qui ne correspond plus MUST être refusée, et le client recommence.

#### Scenario: tête changée entre deux requêtes d'un clone
- **GIVEN** la première requête du clone de bob (annonce des références) a lu la tête H1 et annoncé la tête de sa vue de H1
- **WHEN** un commit H2 qui modifie `dev/` arrive sur `main`, puis la requête suivante (demande des objets) lit H2 et reçoit une demande de la tête de vue de H1
- **THEN** cette requête est refusée et le clone échoue sans rien écrire chez bob
- **AND** un nouveau `git clone` de bob réussit sur H2

#### Scenario: révocation effective à l'opération suivante
- **GIVEN** un super-admin retire carole de `.org/groups/rh-directors.yaml` par un push à travers la passerelle
- **WHEN** carole lance `git fetch` une seconde plus tard
- **THEN** la passerelle lit la nouvelle tête, calcule les droits sur cet état, et `rh/direction/` n'est plus dans sa vue

#### Scenario: on ne s'accorde pas un droit pour l'utiliser dans le même push
- **GIVEN** claire a `write` sur `rh/` au commit de base
- **WHEN** elle pousse un premier commit qui ajoute `"claire": admin` dans `rh/.permissions` et un second qui crée `rh/notes.md`
- **THEN** le push entier est refusé, car son rôle est calculé sur le commit de base pour tous les commits du push
- **AND** `git push` affiche `remote: git-acl: refusé : rh/.permissions : non-autorise : écriture non autorisée sur ce chemin`

### Requirement: Cache de droits indexé par la tête
Un cache de droits indexé par l'identifiant du commit de tête lu par la requête SHALL être permis, car il ne peut pas être périmé ; aucun autre cache de droits MUST exister. Sur un dépôt très actif, un clone peut échouer ponctuellement quand la tête change entre ses requêtes ; la fréquence de ces échecs est à mesurer.

#### Scenario: cache réutilisé pour la même tête
- **GIVEN** la passerelle a calculé les droits de bob sur la tête H1
- **WHEN** une nouvelle requête de bob lit encore H1
- **THEN** elle peut réutiliser ce calcul ; si elle lit H2, elle recalcule sur H2
