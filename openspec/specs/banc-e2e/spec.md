# banc-e2e — spécification

> **Spécification canonique** (source de vérité). Nouvelle capacité, écrite le 9 décembre 2026 d'après [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md) (catalogue des 72 scénarios du module `core`) et [`tests/e2e/README.md`](../../../tests/e2e/README.md) (banc existant). Décisions : [ADR-004](../../../docs/adr/ADR-004-packaging-docker-railway.md) (séparation banc / Railway) et [ADR-005](../../../docs/adr/ADR-005-authentification-duale.md) (fournisseur `dev`). État : le banc existant (`tests/e2e/scenarios/`, scénarios 01 à 20) couvre la lecture et le refus global du push ; les 72 scénarios du catalogue sont à brancher, push compris.

## Purpose

Vérifier la passerelle complète en boîte noire, avec de vrais clients `git`, sans aucune dépendance extérieure : ni fournisseur d'identité réel, ni GitHub, ni réseau. Le banc est la preuve qu'une identité ne voit et ne modifie que ce que ses droits permettent, sans fuite.

Termes : le **banc** est l'ensemble de conteneurs lancé par `tests/e2e/run.sh`. **Hermétique** veut dire que tout ce dont il a besoin tourne dans ses propres conteneurs, détruits à la fin. L'**amont** est le dépôt Git complet que la passerelle protège ; dans le banc, c'est un serveur Git local en conteneur. Le **double oracle** est le fait de vérifier chaque scénario des deux côtés, chez le client et dans l'amont. **Railway** est l'hébergeur du déploiement réel.

## Requirements

### Requirement: Banc hermétique
Le banc SHALL faire tourner, dans un projet Docker isolé : un dépôt amont local (serveur Git en conteneur, compte de service), josh-proxy durci, et la passerelle compilée depuis `server/`. Seule la passerelle MUST être joignable depuis le poste, sur `127.0.0.1`. Le banc MUST NOT dépendre d'un service extérieur (fournisseur d'identité, GitHub, registre privé) pour s'exécuter, hors téléchargement des images de base épinglées. Tout ce qu'il démarre MUST être détruit à la fin.

#### Scenario: banc sans réseau extérieur
- **GIVEN** un poste avec Docker et les images de base déjà présentes, sans accès à GitHub ni au fournisseur d'identité
- **WHEN** on lance `tests/e2e/run.sh`
- **THEN** les scénarios s'exécutent et leur résultat ne dépend pas de ces services

### Requirement: Identité du banc par le fournisseur dev
Les scénarios du module `core` SHALL tourner avec `IDENTITY_PROVIDER=dev` : chaque requête porte `Authorization: Basic <user>:<user>`, et l'identité est le nom d'utilisateur (capacité `identite`). La vérification des jetons OIDC MUST être testée à part, devant un fournisseur d'identité simulé (`tests/idp/`), pour que le banc `core` reste indépendant de toute configuration OIDC.

#### Scenario: identité choisie par le scénario
- **WHEN** un scénario lance `git clone http://bob:bob@127.0.0.1:<port>/private/depot.git`
- **THEN** la passerelle traite la requête avec l'identité `bob`

### Requirement: Séparation du banc et du déploiement Railway
Le banc et le déploiement Railway SHALL utiliser le même code de passerelle, mais jamais la même configuration : le banc tourne en `dev` devant un amont local ; Railway tourne en `oidc` devant le vrai dépôt GitHub, avec l'image privée construite depuis `dist/Dockerfile` (capacité `image-deployable`). Aucune variable `OIDC_*`, aucun jeton GitHub et aucun secret de Railway MUST NOT figurer dans `tests/`.

#### Scenario: aucun secret réel dans le banc
- **WHEN** on cherche dans `tests/` un jeton GitHub, un secret de client OAuth ou une variable de Railway
- **THEN** on n'en trouve aucun

### Requirement: Jeu de données de référence
Les scénarios du catalogue SHALL partir d'un même dépôt initial, décrit dans `tests/e2e/SCENARIOS.md` §2 (super-admins `antoine` et `etienne`, groupes `@dev`, `@rh`, `@rh-directors`, `@managers`, `@all` intégré ; arborescence `/`, `company-brain/`, `dev/`, `dev/archives/`, `rh/`, `rh/direction/`, `rh/archives/confidentiel/`, `users/alice/`, `users/bob/`, `juridique/` ; variante sans `@all` à la racine pour L03, L08 et A05), au format décrit par la capacité `format-permissions` (granularité dossier, pas d'agent). L'amont SHALL être remis à cet état entre deux scénarios qui écrivent.

#### Scenario: remise à zéro entre deux scénarios d'écriture
- **GIVEN** le scénario A04 vient d'ajouter un fichier dans `dev/`
- **WHEN** le scénario A05 démarre
- **THEN** l'amont est à nouveau à l'état initial du jeu de données

### Requirement: Double oracle
Chaque scénario SHALL vérifier le résultat des deux côtés. Côté client : code de retour de `git` ; en cas de refus, le code HTTP (401, 403, 404, 503) ou la ligne `remote: git-acl: refusé : <chemin> : <code> : <explication>` ; après un clone ou un fetch, la liste exacte des fichiers, et l'absence de tout objet, nom ou contenu interdit dans `git rev-list --all --objects` et `git log --all` ; après un push accepté, aucune divergence au fetch suivant. Côté amont : en cas de refus, tête strictement inchangée et aucune branche créée ; en cas d'acceptation, tête avancée des seuls commits attendus, seule la branche `main`, historique linéaire ; dans tous les cas, identifiants d'arbre (`git rev-parse main:<dossier>`) des dossiers cachés ou non concernés strictement inchangés.

#### Scenario: refus sans fuite
- **GIVEN** bob n'a aucun droit sur `rh/`
- **WHEN** bob pousse un fichier dans `rh/`
- **THEN** le client voit un refus de code `non-autorise` qui ne cite que le chemin poussé, et la tête de l'amont n'a pas bougé

### Requirement: Catalogue des 72 scénarios
Le banc SHALL couvrir le catalogue de `tests/e2e/SCENARIOS.md` §3, du plus simple au plus complexe : lecture et visibilité (L01–L14), ajout (A01–A16), suppression (S01–S11), modification (M01–M14), collisions et chemins cachés (C01–C12), déplacements, protocole Git et dynamique des droits (X01–X15). Chaque scénario SHALL porter un statut de suivi (à faire, partiellement couvert, couvert) et MUST être relié à l'exigence qu'il vérifie dans les spécifications canoniques.

#### Scenario: suivi d'un scénario
- **WHEN** on ouvre l'entrée S07 du catalogue
- **THEN** elle indique son statut et l'exigence vérifiée (suppression d'un dossier visible qui contient un sous-dossier caché, capacité `controle-push`)

### Requirement: Classes de résultats et code de sortie
Chaque vérification SHALL être classée **DOIT TENIR** (une promesse de la spécification : un échec fait échouer le banc), **OBSERVATION** (comportement constaté, consigné avec sa valeur) ou **ÉCART SPEC** (différence connue avec la spécification, consignée telle quelle, jamais masquée, sans faire échouer le banc). Le banc MUST sortir avec 0 si tout ce qui doit tenir tient, 1 sinon, 3 si l'environnement ne démarre pas.

#### Scenario: écart connu
- **GIVEN** le push n'est pas encore construit et répond 403
- **WHEN** le banc lance un scénario d'ajout accepté par la spécification
- **THEN** le résultat est consigné en ÉCART SPEC tant que la fonction n'est pas livrée, puis en DOIT TENIR une fois livrée

### Requirement: Exécution en intégration continue
Le banc SHALL être lancé en intégration continue (GitHub Actions, `.github/workflows/`) à chaque demande de fusion qui touche `server/` ou `tests/`, sans secret. Deux bancs MUST pouvoir tourner en même temps sur la même machine (`GITACL_E2E_PROJECT=<nom>`).

#### Scenario: demande de fusion qui casse une règle
- **GIVEN** une modification de `server/` qui sert un fichier caché à `bob`
- **WHEN** l'intégration continue lance le banc
- **THEN** le banc sort avec 1 et la demande de fusion est marquée en échec
