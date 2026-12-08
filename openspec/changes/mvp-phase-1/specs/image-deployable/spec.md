## Purpose

Définir l'image de conteneur unique qui livre le MVP de git-acl : ce qu'elle contient, comment on la configure, quand elle s'arrête et quand elle attend, comment une plateforme (Cloud Run, Fly, Docker) sait qu'elle est vivante et prête, ce qu'elle garde, comment elle entretient josh-proxy et ce qu'elle journalise.

Termes : une « image » est le paquet qu'on déploie ; une « instance » est une copie qui tourne. Le « digest » d'une image est son empreinte, qui désigne une version exacte et immuable. amd64 et arm64 sont les deux familles de processeurs visées (serveurs Intel/AMD, et puces ARM comme les Mac récents). Un « processus non privilégié » tourne sans les droits d'administrateur du système. Le « point de contrôle de vie » dit si le processus répond ; le « point de contrôle de disponibilité » dit s'il peut servir des opérations Git. josh-proxy est le logiciel placé derrière la passerelle qui calcule les vues filtrées. Le « jeton amont » est le jeton de service qui donne accès au dépôt GitHub. Un « fichier de paquet » est un fichier où Git range des objets compressés. Codes HTTP cités : 200 succès, 503 service indisponible.

## ADDED Requirements

### Requirement: Contenu de l'image
L'image SHALL contenir la passerelle git-acl et josh-proxy à la version `r26.08.28`, désignée par son digest, non modifié. Elle MUST être publiée pour amd64 et arm64 sous un même nom, et toutes les images de base MUST être désignées par leur digest.

#### Scenario: même image sur deux architectures
- **WHEN** on lance l'image sur un serveur amd64 puis sur un Mac arm64
- **THEN** les deux instances démarrent, et la version de josh-proxy annoncée par `/ready` est `r26.08.28` dans les deux cas

### Requirement: Processus non privilégié
Tous les processus de l'image MUST tourner sous un utilisateur non administrateur, sans capacité système supplémentaire, et l'image MUST fonctionner avec un système de fichiers en lecture seule hormis le dossier temporaire `/tmp`.

#### Scenario: utilisateur du conteneur
- **WHEN** on lance `docker run --read-only --tmpfs /tmp …` (système de fichiers en lecture seule, avec un dossier `/tmp` en mémoire seul accessible en écriture) puis on liste les processus
- **THEN** aucun processus ne tourne sous l'utilisateur `root` et l'instance devient prête

### Requirement: Un seul port exposé
La passerelle SHALL écouter sur le port donné par `PORT` (défaut 8080), sur toutes les interfaces. josh-proxy MUST écouter seulement sur l'interface locale du conteneur (`127.0.0.1`) et ne jamais être joignable depuis l'extérieur.

#### Scenario: josh injoignable de l'extérieur
- **GIVEN** une instance lancée avec `PORT=8080`
- **WHEN** on liste depuis l'extérieur du conteneur les ports ouverts sur son adresse
- **THEN** seul le port 8080 répond

### Requirement: josh-proxy durci
josh-proxy MUST être lancé avec `uploadpack.allowAnySHA1InWant`, `uploadpack.allowReachableSHA1InWant` et `uploadpack.allowTipSHA1InWant` à `false`, imposés par les variables d'environnement `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>` et `GIT_CONFIG_VALUE_<n>` (variables que Git lit comme des réglages, avant tout fichier de configuration). Ces trois réglages permettent sinon d'obtenir un objet caché par son identifiant.

#### Scenario: réglage durci vérifié (12)
- **WHEN** le banc `tests/phase0/` lance le scénario 12 contre josh-proxy tel que l'image le démarre
- **THEN** la demande d'un objet caché par son identifiant est refusée

### Requirement: Entretien du dépôt interne de josh
La passerelle MUST regrouper à chaud les fichiers de paquet du dépôt interne de josh-proxy (dans `/tmp`) avant qu'ils n'atteignent 32, sans arrêter josh ni changer les identifiants des vues, par la commande vérifiée citée dans `design.md`. Au-delà de 32, tout push échoue (scénario 19) et l'option `--gc` de josh ne regroupe que toutes les 60 minutes. Un regroupement qui supprime les objets sans référence (`git repack -a -d` sans `--cruft`) MUST NOT être lancé : il corrompt ce dépôt.

#### Scenario: longue série de pushs sur une instance
- **GIVEN** une instance neuve
- **WHEN** on enchaîne 45 pushs acceptables et 45 clones à travers la passerelle sur cette même instance
- **THEN** tous les pushs réussissent, sans l'erreur de josh-proxy `The slotmap turned out to be too small with 32 entries`

#### Scenario: regroupement sans effet sur les vues (19)
- **GIVEN** le dépôt interne de josh compte 34 fichiers de paquet et des clones sont en cours
- **WHEN** la passerelle lance le regroupement
- **THEN** il reste un seul fichier de paquet, les clones en cours réussissent, les têtes des vues gardent leurs identifiants et le push suivant réussit

### Requirement: Variables obligatoires
L'instance MUST exiger : `UPSTREAM_REPO_URL` (adresse https du dépôt amont), `UPSTREAM_TOKEN` (jeton amont), `OIDC_CLIENT_ID` et `OIDC_CLIENT_SECRET` (client web déclaré chez le fournisseur d'identité), `PUBLIC_URL` (adresse https publique de la passerelle, sans chemin, aussi destinataire des jetons d'agents) et `ORG_DOMAIN` (domaine de l'organisation, en minuscules).

#### Scenario: variable obligatoire absente
- **GIVEN** `ORG_DOMAIN` n'est pas défini
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et le message `configuration invalide : ORG_DOMAIN est obligatoire`

### Requirement: Variables facultatives
L'instance SHALL accepter `PORT` (défaut 8080) et `OIDC_ISSUER` (défaut `https://accounts.google.com`). Aucune autre variable ne change le comportement.

#### Scenario: émetteur non Google signalé
- **GIVEN** `OIDC_ISSUER=https://idp.acme.test`
- **WHEN** le conteneur démarre
- **THEN** le journal de démarrage contient un avertissement qui cite cet émetteur, et `/ready` l'affiche

### Requirement: Erreur de configuration contre panne de réseau
Une erreur de configuration (variable absente ou mal formée, adresse non https, émetteur annoncé différent de l'émetteur configuré) MUST arrêter le processus avec un code non nul et un message `configuration invalide : …` qui liste toutes les erreurs, sans valeur de secret. Une panne de réseau (fournisseur d'identité ou dépôt amont injoignable) MUST NOT arrêter le processus : `/ready` répond HTTP 503 et la passerelle réessaie régulièrement.

#### Scenario: adresse non https
- **GIVEN** `PUBLIC_URL=http://git.acme.test`
- **WHEN** le conteneur démarre
- **THEN** il s'arrête avec `configuration invalide : PUBLIC_URL doit être en https`

#### Scenario: plusieurs erreurs sans secret
- **GIVEN** `UPSTREAM_TOKEN` vaut `ghp_secret123` et `ORG_DOMAIN` et `PUBLIC_URL` sont absents
- **WHEN** le conteneur démarre
- **THEN** le message cite `ORG_DOMAIN est obligatoire` et `PUBLIC_URL est obligatoire`, et `ghp_secret123` n'apparaît pas dans la sortie

#### Scenario: dépôt amont injoignable au démarrage
- **GIVEN** GitHub ne répond pas
- **WHEN** le conteneur démarre
- **THEN** le processus reste en vie, `/healthz` répond HTTP 200 et `/ready` HTTP 503, puis `/ready` passe à HTTP 200 sans redémarrage quand GitHub répond

### Requirement: Point de contrôle de vie
`GET /healthz` SHALL répondre HTTP 200 dès que le processus de la passerelle répond, sans authentification et sans dépendre d'aucun service extérieur.

#### Scenario: fournisseur d'identité indisponible
- **GIVEN** une instance démarrée, puis le fournisseur d'identité devient injoignable
- **WHEN** la plateforme appelle `/healthz`
- **THEN** la réponse est HTTP 200

### Requirement: Point de contrôle de disponibilité
`GET /ready` SHALL répondre HTTP 200 seulement si : josh-proxy répond en local avec les trois réglages durcis, la découverte et les clés du fournisseur sont chargées, et le dépôt amont répond avec le jeton amont et contient `main`. Sinon HTTP 503. Le corps MUST lister chaque vérification et son résultat, avec la version de josh-proxy et l'émetteur, sans secret.

#### Scenario: jeton amont révoqué
- **GIVEN** le jeton amont a été révoqué sur GitHub
- **WHEN** la plateforme appelle `/ready`
- **THEN** la réponse est HTTP 503 et le corps indique `dépôt amont : refusé (401)`

#### Scenario: instance prête
- **WHEN** toutes les vérifications réussissent
- **THEN** `/ready` répond HTTP 200 et le corps indique `josh-proxy r26.08.28`, l'émetteur et `dépôt amont : ok`

### Requirement: Aucun état durable
L'instance MUST NOT utiliser de base de données, de volume persistant ni de cache extérieur. Elle SHALL n'écrire que dans le dossier temporaire, dont la perte au redémarrage n'a aucune conséquence fonctionnelle, et plusieurs instances SHALL pouvoir servir en même temps.

#### Scenario: opérations réparties sur deux instances
- **GIVEN** deux instances neuves derrière la même adresse
- **WHEN** bob clone sur la première puis lance `git fetch` sur la seconde
- **THEN** le fetch ne reçoit aucun commit et `origin/main` garde le même identifiant

#### Scenario: premier clone après démarrage à vide (11)
- **GIVEN** une instance qui vient de démarrer avec un dossier temporaire vide
- **WHEN** alice clone
- **THEN** le clone réussit sans autre action

### Requirement: Jeton amont confiné
Le jeton amont MUST être utilisé seulement entre l'instance et le dépôt amont : jamais renvoyé à un client, jamais écrit dans le journal, un message d'erreur ou une réponse de `/ready`. Les identifiants envoyés par un client MUST NOT être transmis au dépôt amont.

#### Scenario: erreur du dépôt amont
- **GIVEN** le dépôt amont refuse un push de bob
- **WHEN** la passerelle relaie le refus
- **THEN** ni la réponse à bob ni le journal ne contiennent le jeton amont, et le dépôt amont n'a vu que le jeton amont

### Requirement: Journal minimal
L'instance SHALL écrire une ligne JSON (format texte structuré) par opération sur la sortie standard : date, identifiant et type (humain ou agent) ou `anonyme`, opération (`connexion`, `lecture`, `push`, `contrôle`), résultat, code HTTP, durée, et pour un push les têtes amont avant et après et les codes de refus. Elle MUST NOT y écrire de jeton, de contenu de fichier, de chemin ni de message de commit.

#### Scenario: push refusé journalisé
- **WHEN** bob pousse `rh/direction/notes.md` et reçoit un refus `non-autorise`
- **THEN** le journal contient une ligne avec `bob`, `humain`, `push`, `refusé`, le code `non-autorise`, et ne contient pas `rh/direction/notes.md`

#### Scenario: page de connexion journalisée
- **WHEN** alice se connecte sur la page web
- **THEN** le journal contient une ligne `connexion` avec `alice` et ne contient pas son jeton
