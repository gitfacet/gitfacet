## Purpose

Définir l'image de conteneur unique qui livre le MVP de git-acl : ce qu'elle contient, comment on la configure (selon le fournisseur d'identité choisi, `oidc` ou `dev`, capacité `identite`), quand elle s'arrête et quand elle attend, comment une plateforme (Cloud Run, Fly, Docker) sait qu'elle est vivante et prête, ce qu'elle garde, comment elle entretient josh-proxy et ce qu'elle journalise ; et ce que le déploiement doit poser sur le dépôt amont pour que ses garanties tiennent.

Une « règle de branche » (*ruleset* chez GitHub) est un réglage du dépôt GitHub qui restreint qui peut écrire sur une branche ; sa « liste d'exemption » (*bypass list*) nomme les seuls acteurs qui y échappent. Un « administrateur du dépôt GitHub » est un compte qui a le rôle d'administration du dépôt (ou de propriétaire de l'organisation) chez GitHub ; il peut modifier ou désactiver la règle.

Termes : une « image » est le paquet qu'on déploie ; une « instance » est une copie qui tourne. Le « digest » d'une image est son empreinte, qui désigne une version exacte et immuable. amd64 et arm64 sont les deux familles de processeurs visées (serveurs Intel/AMD, et puces ARM comme les Mac récents). Un « processus non privilégié » tourne sans les droits d'administrateur du système. Le « point de contrôle de vie » dit si le processus répond ; le « point de contrôle de disponibilité » dit s'il peut servir des opérations Git. josh-proxy est le logiciel placé derrière la passerelle qui calcule les vues filtrées. Le « jeton amont » est le jeton de service qui donne accès au dépôt GitHub. Un « fichier de paquet » est un fichier où Git range des objets compressés. Codes HTTP cités : 200 succès, 503 service indisponible.

## ADDED Requirements

### Requirement: Contenu de l'image
L'image SHALL contenir la passerelle git-acl, josh-proxy à la version `r26.08.28` désignée par son digest, non modifié, et git à une version épinglée, écrite dans le journal de démarrage (la détection des déplacements en dépend). Elle MUST être publiée pour amd64 et arm64 sous un même nom ; toutes les images de base MUST être désignées par leur digest. Une montée de version de git SHALL être testée avant mise en service.

#### Scenario: même image sur deux architectures
- **WHEN** on lance l'image sur un serveur amd64 puis sur un Mac arm64
- **THEN** les deux instances démarrent, et la version de josh-proxy écrite dans le journal de démarrage est `r26.08.28` dans les deux cas
- **AND** la version de git écrite dans le journal de démarrage est la même dans les deux cas, celle épinglée dans l'image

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
La passerelle MUST regrouper à chaud les fichiers de paquet du dépôt interne de josh-proxy (dans `/tmp`) dès qu'ils atteignent 20, avec une marge sous la limite de 32 au-delà de laquelle tout push échoue (scénario 19), sans arrêter josh ni changer les identifiants des vues, par la commande vérifiée citée dans `design.md`. `git repack -a -d` sans `--cruft`, qui supprime les objets sans référence, MUST NOT être lancé : il corrompt ce dépôt.

#### Scenario: seuil de regroupement
- **GIVEN** le dépôt interne de josh compte 19 fichiers de paquet
- **WHEN** un clone en ajoute un vingtième
- **THEN** la passerelle lance le regroupement, et il reste ensuite un seul fichier de paquet

#### Scenario: longue série de pushs sur une instance
- **GIVEN** une instance neuve
- **WHEN** on enchaîne 45 pushs acceptables et 45 clones à travers la passerelle sur cette même instance
- **THEN** tous les pushs réussissent, sans l'erreur de josh-proxy `The slotmap turned out to be too small with 32 entries`

#### Scenario: regroupement sans effet sur les vues (19)
- **GIVEN** le dépôt interne de josh compte 34 fichiers de paquet et des clones sont en cours
- **WHEN** la passerelle lance le regroupement
- **THEN** il reste un seul fichier de paquet, les clones en cours réussissent, les têtes des vues gardent leurs identifiants et le push suivant réussit

### Requirement: Regroupement jamais simultané d'un push
Le regroupement du dépôt interne de josh-proxy et la transmission d'un push à josh-proxy MUST s'exclure mutuellement sur une instance, par un verrou : un regroupement attend la fin des pushs en cours de transmission, et un push attend la fin du regroupement en cours. Le regroupement à chaud n'est vérifié que pendant des clones (scénario 19), pas pendant des pushs.

#### Scenario: push arrivé pendant un regroupement
- **GIVEN** la passerelle a lancé un regroupement
- **WHEN** le push autorisé de bob est prêt à être transmis à josh-proxy
- **THEN** la transmission attend la fin du regroupement, puis le push réussit

#### Scenario: pushs simultanés autour d'un regroupement
- **GIVEN** une instance dont le dépôt interne de josh compte 19 fichiers de paquet
- **WHEN** dix personnes poussent en même temps des changements autorisés sur des dossiers différents
- **THEN** aucun push n'échoue à cause du regroupement : chacun est accepté ou refusé avec le code `amont` parce que `main` a changé

### Requirement: Variables obligatoires
L'instance MUST toujours exiger `UPSTREAM_REPO_URL` (adresse https du dépôt amont) et `UPSTREAM_TOKEN` (jeton amont). Avec le fournisseur d'identité `oidc` (capacité `identite`), elle MUST exiger aussi `OIDC_CLIENT_ID` et `OIDC_CLIENT_SECRET` (client web déclaré chez le fournisseur d'identité), `PUBLIC_URL` (adresse https publique de la passerelle, sans chemin, aussi destinataire des jetons d'agents) et `ORG_DOMAIN` (domaine de l'organisation, en minuscules).

#### Scenario: variable obligatoire absente
- **GIVEN** `IDENTITY_PROVIDER` n'est pas défini et `ORG_DOMAIN` n'est pas défini
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et le message `configuration invalide : ORG_DOMAIN est obligatoire`

#### Scenario: instance en dev avec deux variables
- **GIVEN** `IDENTITY_PROVIDER=dev`, `UPSTREAM_REPO_URL` et `UPSTREAM_TOKEN` définis, aucune autre variable
- **WHEN** le conteneur démarre
- **THEN** l'instance démarre, avec l'avertissement du fournisseur `dev` (capacité `identite`)

### Requirement: Variables facultatives
L'instance SHALL accepter `PORT` (défaut 8080), `IDENTITY_PROVIDER` (`oidc` ou `dev`, défaut `oidc`, capacité `identite`) et, avec `oidc` seulement, `OIDC_ISSUER` (défaut `https://accounts.google.com`). Avec `dev`, toute variable `OIDC_*` MUST arrêter le démarrage (capacité `identite`) ; `PUBLIC_URL` et `ORG_DOMAIN` MUST être ignorées et leurs noms écrits au démarrage dans un avertissement. Aucune autre variable ne change le comportement.

#### Scenario: émetteur non Google signalé
- **GIVEN** `OIDC_ISSUER=https://idp.acme.test`
- **WHEN** le conteneur démarre
- **THEN** l'émetteur est journalisé au démarrage, avec un avertissement qui le cite ; `/ready` ne l'affiche pas

#### Scenario: variables de production ignorées en dev
- **GIVEN** `IDENTITY_PROVIDER=dev` et `ORG_DOMAIN=acme.test` défini, sans variable `OIDC_*`
- **WHEN** le conteneur démarre
- **THEN** le journal de démarrage contient un avertissement qui cite `ORG_DOMAIN` comme ignorée

#### Scenario: variable OIDC_* refusée en dev
- **GIVEN** `IDENTITY_PROVIDER=dev` et `OIDC_ISSUER=https://accounts.google.com` défini
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et un message `configuration invalide : …` qui cite `OIDC_ISSUER`

### Requirement: Erreur de configuration contre panne de réseau
Une erreur de configuration (variable absente ou mal formée, adresse non https, émetteur annoncé différent de l'émetteur configuré) MUST arrêter le processus avec un code non nul et un message `configuration invalide : …` qui liste toutes les erreurs, sans valeur de secret. Une panne de réseau (fournisseur d'identité ou dépôt amont injoignable) MUST NOT arrêter le processus : `/ready` et les requêtes Git qui en dépendent répondent HTTP 503, et la passerelle réessaie.

#### Scenario: adresse non https
- **GIVEN** le fournisseur `oidc` est actif et `PUBLIC_URL=http://git.acme.test`
- **WHEN** le conteneur démarre
- **THEN** il s'arrête avec `configuration invalide : PUBLIC_URL doit être en https`

#### Scenario: plusieurs erreurs sans secret
- **GIVEN** le fournisseur `oidc` est actif, `UPSTREAM_TOKEN` vaut `ghp_secret123` et `ORG_DOMAIN` et `PUBLIC_URL` sont absents
- **WHEN** le conteneur démarre
- **THEN** le message cite `ORG_DOMAIN est obligatoire` et `PUBLIC_URL est obligatoire`, et `ghp_secret123` n'apparaît pas dans la sortie

#### Scenario: dépôt amont injoignable au démarrage
- **GIVEN** GitHub ne répond pas
- **WHEN** le conteneur démarre
- **THEN** le processus reste en vie, `/healthz` répond HTTP 200 et `/ready` HTTP 503, puis `/ready` passe à HTTP 200 sans redémarrage quand GitHub répond

### Requirement: Point de contrôle de vie
`GET /healthz` SHALL répondre HTTP 200 dès que le processus de la passerelle répond, sans authentification, sans corps et sans dépendre d'aucun service extérieur.

#### Scenario: fournisseur d'identité indisponible
- **GIVEN** une instance démarrée, puis le fournisseur d'identité devient injoignable
- **WHEN** la plateforme appelle `/healthz`
- **THEN** la réponse est HTTP 200

### Requirement: Point de contrôle de disponibilité
`GET /ready` SHALL répondre HTTP 200 seulement si : josh-proxy répond en local avec les trois réglages durcis, avec `oidc`, la découverte et les clés de l'émetteur sont chargées, et le dépôt amont répond avec le jeton amont et contient `main`. Sinon HTTP 503. Les sondes de l'hébergeur n'envoient pas d'identifiants : `/ready` et `/healthz` sont donc publics et MUST ne renvoyer que le code de réponse, sans version, émetteur ni état du dépôt amont. Le détail va dans le journal, sans secret.

#### Scenario: jeton amont révoqué
- **GIVEN** le jeton amont a été révoqué sur GitHub
- **WHEN** la plateforme appelle `/ready`
- **THEN** la réponse est HTTP 503 avec un corps vide, et le journal indique `dépôt amont : refusé (401)`

#### Scenario: instance prête
- **WHEN** toutes les vérifications réussissent
- **THEN** `/ready` répond HTTP 200 sans détail, et le journal indique `josh-proxy r26.08.28`, avec `oidc` l'émetteur, et `dépôt amont : ok`
- **AND** avec `dev`, le journal de démarrage contient en plus une ligne JSON qui porte `fournisseur` à `dev` et l'avertissement du fournisseur `dev` en entier (capacité `identite`)

### Requirement: Adresses servies
Avec tout fournisseur, la passerelle SHALL servir `GET /healthz`, `GET /ready` et, pour le dépôt, `GET /<nom>.git/info/refs?service=git-upload-pack` ou `?service=git-receive-pack`, `POST /<nom>.git/git-upload-pack` et `POST /<nom>.git/git-receive-pack`. Avec `oidc` seulement, elle SHALL servir aussi `GET /` (page de connexion) et `GET /auth/callback` (retour de connexion). Toute autre adresse MUST recevoir HTTP 404 (sous `/<nom>.git`, après authentification).

#### Scenario: adresse inconnue
- **WHEN** on appelle `GET /admin` sans identifiants
- **THEN** la réponse est HTTP 404

#### Scenario: pas de page de connexion avec dev
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** on appelle `GET /`, puis `GET /auth/callback`
- **THEN** les deux réponses sont HTTP 404
- **AND** `GET /healthz` répond HTTP 200, comme avec `oidc`

### Requirement: Aucune mise en cache des réponses
Toute réponse de la passerelle MUST porter `Cache-Control: no-store, private` et `Vary: Authorization`. Le premier en-tête interdit à tout navigateur, proxy ou cache intermédiaire de garder la réponse ; le second dit que la réponse dépend des identifiants envoyés, donc qu'une réponse faite pour une personne ne vaut pas pour une autre. La même adresse renvoie en effet un contenu différent selon la personne.

#### Scenario: en-têtes d'une lecture
- **WHEN** bob lance `git fetch`
- **THEN** chaque réponse HTTP de la passerelle porte `Cache-Control: no-store, private` et `Vary: Authorization`

### Requirement: Aucun état durable
L'instance MUST NOT utiliser de base de données, de volume persistant ni de cache extérieur. Elle SHALL n'écrire que dans le dossier temporaire, dont la perte au redémarrage n'a aucune conséquence fonctionnelle, et plusieurs instances SHALL pouvoir servir en même temps. Sur Cloud Run, ce dossier est en mémoire : le cache de josh et chaque dépôt temporaire de push consomment la mémoire de l'instance.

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

### Requirement: Écriture sur main réservée à la passerelle
Le dépôt amont MUST porter une règle de branche active sur `main` qui en bloque la mise à jour, la suppression et l'écriture forcée, exige un historique linéaire, et n'exempte que l'identité avec laquelle la passerelle écrit dans l'amont. Sans elle, les garanties du contrôle du push ne tiennent pas. L'accès en lecture au dépôt GitHub MUST être réservé séparément aux super-admins et à cette identité : la règle ne limite pas la lecture.

#### Scenario: push direct d'un super-admin
- **GIVEN** la règle de branche est active sur `main`
- **WHEN** etienne, administrateur du dépôt GitHub, pousse un commit sur `main` avec son propre compte GitHub, sans passer par la passerelle
- **THEN** GitHub refuse le push et `main` est inchangé

#### Scenario: push à travers la passerelle
- **GIVEN** la règle de branche est active sur `main`
- **WHEN** bob pousse un changement autorisé de `dev/choix-tech.md` à travers la passerelle
- **THEN** le push est accepté, car la passerelle écrit avec l'identité exemptée

#### Scenario: modification par l'interface web ou fusion d'une demande de fusion
- **GIVEN** la règle de branche est active sur `main`
- **WHEN** un administrateur du dépôt modifie un fichier de `main` dans l'interface web de GitHub, ou fusionne une demande de fusion vers `main`
- **THEN** GitHub refuse l'écriture (à confirmer par un essai réel sur GitHub.com, que la documentation de GitHub ne tranche pas)

### Requirement: Ordre de mise en service
La mise en service d'un dépôt SHALL suivre cet ordre : (1) un super-admin fait directement sur GitHub le commit de migration qui ajoute `.org/` et les `.permissions` ; (2) un administrateur du dépôt active la règle de branche de `main` ; (3) la passerelle démarre. Après l'étape 2, toute écriture sur `main` MUST passer par la passerelle : aucune demande de fusion fusionnée sur GitHub, aucun robot ni intégration continue qui écrit directement.

#### Scenario: robot qui écrivait directement
- **GIVEN** une intégration continue poussait chaque nuit un fichier généré sur `main` avec un jeton GitHub
- **WHEN** elle pousse après l'étape 2
- **THEN** GitHub refuse son push ; pour continuer, elle doit pousser à travers la passerelle, comme un agent déclaré dans `.org/agents.yaml`

#### Scenario: dépôt déjà utilisé
- **GIVEN** un dépôt utilisé depuis des mois, sans fichier de droits
- **WHEN** il est mis en service dans cet ordre
- **THEN** son historique antérieur au commit de migration est invisible à travers la passerelle (capacité `vue-filtree`, exigence « États des droits invalides dans l'historique »)

### Requirement: Procédure de secours sur le dépôt amont
Après la mise en service, une écriture directe sur GitHub SHALL rester exceptionnelle et suivre cette procédure : un administrateur du dépôt GitHub désactive volontairement la règle de branche, fait la correction directement sur GitHub, puis réactive la règle. Ce qui est écrit pendant ce temps échappe à tous les contrôles du push ; la documentation MUST le dire, avec les moyens de GitHub pour le constater après coup (historique des versions de la règle, journal d'audit).

#### Scenario: plus aucun super-admin réel
- **GIVEN** `.org/admins.yaml` ne contient plus que `etiene`, identifiant qui n'existe pas
- **WHEN** un administrateur du dépôt GitHub lève la règle, corrige `.org/admins.yaml` sur GitHub, puis réactive la règle
- **THEN** etienne redevient super-admin à l'opération suivante, et toute écriture repasse par la passerelle

#### Scenario: fichier de droits invalide à la tête
- **GIVEN** la passerelle répond HTTP 503 à tous parce qu'un fichier de droits invalide est à la tête de `main`, donc refuse aussi tout push
- **WHEN** un administrateur du dépôt applique la procédure pour corriger ce fichier
- **THEN** la passerelle sert de nouveau les vues dès l'opération suivante

### Requirement: Journal minimal
L'instance SHALL écrire une ligne JSON (format texte structuré) par opération sur la sortie standard : date, fournisseur d'identité actif (`oidc` ou `dev`), identifiant et type (humain ou agent) ou `anonyme`, opération (`connexion`, `lecture`, `push`, `contrôle`), résultat, code HTTP, durée, et pour un push les têtes amont avant et après et les codes de refus. Elle MUST NOT y écrire de jeton, de contenu de fichier, de chemin ni de message de commit.

#### Scenario: push refusé journalisé
- **WHEN** bob pousse `rh/direction/notes.md` et reçoit un refus `non-autorise`
- **THEN** le journal contient une ligne avec `bob`, `humain`, `push`, `refusé`, le code `non-autorise`, et ne contient pas `rh/direction/notes.md`

#### Scenario: page de connexion journalisée
- **WHEN** alice se connecte sur la page web
- **THEN** le journal contient une ligne `connexion` avec `alice` et ne contient pas son jeton
