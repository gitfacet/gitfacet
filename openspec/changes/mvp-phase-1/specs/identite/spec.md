## Purpose

Définir comment la passerelle git-acl établit qui fait une opération Git, sans secret de signature propre ni état. L'identité est une **brique interchangeable** derrière une interface unique (échange d'architecture du 9/12/2026) : la passerelle remet à la brique le jeton reçu de `git` et lui pose une seule question, « qui a fait cette requête ? ». Cette capacité définit cette interface, ce que la brique rend, la frontière avec le reste de la passerelle, puis les deux fournisseurs du MVP : `dev` (le jeton est l'identifiant) et `oidc` (jeton d'identité Google Workspace, 18 contrôles).

Ce qui est acté et ce qui est proposé : le principe d'une brique interchangeable, son interface « prends ce jeton et dis-moi qui a fait la requête » et l'existence d'un fournisseur trivial où le jeton est l'identifiant sont actés par l'échange du 9/12/2026. Les noms `IDENTITY_PROVIDER`, `dev` et `oidc`, le texte exact de l'avertissement du fournisseur `dev`, la réponse typée et la troisième réponse « indisponible » sont **proposés, à confirmer** ; les exigences ci-dessous sont écrites avec ces noms pour rester vérifiables.

Termes généraux : la **brique d'identité** est la partie de la passerelle qui reconnaît le porteur d'un jeton ; un **fournisseur** (`oidc` ou `dev`, en police de code) est une implémentation de cette brique, choisie par configuration. La réponse **« indisponible »** veut dire que la brique ne peut pas trancher parce qu'un service dont elle dépend ne répond pas (par exemple les clés publiques de Google) ; ce n'est ni une identité ni un refus. Le **cœur** est tout le reste de la passerelle : lecture du dépôt, résolution des droits, vue filtrée, contrôle du push. Le **jeton** est ce que `git` présente comme mot de passe. HTTP Basic est la façon standard dont `git` envoie un nom d'utilisateur et un mot de passe. Un **relais** (répartiteur de charge, proxy inverse) est un serveur placé devant la passerelle qui lui transmet les requêtes. Codes HTTP cités : 400 requête invalide, 401 non authentifié, 404 introuvable, 503 service indisponible.

Termes du fournisseur `oidc` : OIDC (OpenID Connect) est le protocole standard « Se connecter avec Google ». Le « fournisseur d'identité » est le service externe qui authentifie les personnes (Google Workspace en production) ; son « émetteur » est son adresse officielle. Un « jeton d'identité » (ID token) est un petit texte signé par ce service, au format JWT (JSON Web Token : trois parties encodées séparées par des points), qui contient des champs : `iss` (émetteur), `aud` (destinataire prévu), `exp` (expiration), `iat` (date d'émission), `email`, `email_verified` (le fournisseur a vérifié l'adresse), `hd` (domaine Google Workspace de la personne, absent pour un compte personnel ou un compte de service), `nonce` (valeur aléatoire liant le jeton à une connexion navigateur). Un « compte de service » est un compte Google destiné à un programme. Le parcours « code d'autorisation avec PKCE » est la connexion standard d'un site : le fournisseur renvoie un code à usage unique, que seule la passerelle peut échanger contre le jeton grâce à une valeur secrète tirée au départ, le « vérificateur PKCE ». `state` est une valeur aléatoire qui protège le retour contre une connexion lancée par un tiers. Attributs de cookie : le préfixe `__Host-` fait que le navigateur ne l'envoie qu'à cette adresse exacte, en https ; `HttpOnly` le rend illisible par les scripts de la page ; `Secure` le réserve au https ; `SameSite=Lax` l'envoie au retour depuis Google mais pas sur les requêtes lancées par d'autres sites.

Les 18 contrôles : le contrôle 18 (lecture du jeton dans le mot de passe) est fait par le cœur pour tout fournisseur ; les contrôles 1 à 17 sont ceux du fournisseur `oidc`, sauf la seconde moitié du contrôle 14 (le compte doit être déclaré dans `.org/agents.yaml`), faite par le cœur. Les numéros entre parenthèses renvoient aux cas de `tests/idp/cases.mjs`, banc du fournisseur `oidc`. Domaine de l'organisation dans les exemples : `acme.test` ; adresse publique de la passerelle : `https://git.acme.test`.

## ADDED Requirements

### Requirement: Interface de la brique d'identité
Pour chaque requête Git, la passerelle SHALL poser une seule question à la brique d'identité, « qui a fait cette requête ? », avec pour seule entrée le jeton reçu de `git`. La brique MUST rendre une seule de trois réponses : une identité ; un refus, qui donne HTTP 401 ; « indisponible », qui donne HTTP 503 sans repli vers un autre fournisseur. La brique MUST NOT décider d'aucun droit ni lire le dépôt : agents déclarés, groupes, `@all` et super-admins restent dans le cœur.

#### Scenario: identité rendue puis droits calculés par le cœur
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** bob lance `git clone` avec `bob` comme mot de passe
- **THEN** la brique rend la personne `bob`, sans rien savoir de ses droits
- **AND** le cœur calcule sa vue d'après `.org/` et les `.permissions` du dépôt

#### Scenario: refus de la brique
- **WHEN** la brique refuse le jeton présenté
- **THEN** la passerelle répond HTTP 401 et le cœur ne lit ni les droits ni la vue

#### Scenario: fournisseur d'identité en panne, jeton gardé
- **GIVEN** le fournisseur `oidc` est actif, alice a enregistré un jeton valide dans l'assistant d'identifiants de git, et l'adresse des clés publiques de Google ne répond plus au moment où la brique doit les recharger
- **WHEN** alice lance `git fetch`
- **THEN** la brique rend « indisponible » et la passerelle répond HTTP 503, sans en-tête `WWW-Authenticate`
- **AND** `git` affiche une erreur du serveur, pas `Authentication failed`, et ne demande pas d'effacer le jeton enregistré (il ne le fait qu'après un HTTP 401)
- **AND** aucun autre fournisseur n'est essayé

### Requirement: Forme de l'identité rendue
La brique SHALL rendre une identité typée : « personne » avec un identifiant conforme à `^[a-z0-9][a-z0-9._-]*$` sans préfixe `agent-` ; « agent désigné par son email », en minuscules, avec exactement un `@` ; « agent désigné par son identifiant », conforme à `^agent-[a-z0-9][a-z0-9._-]*$`. Toute réponse sans type, ou dont la valeur ne respecte pas la forme de son type, MUST être traitée comme un refus. Une personne SHALL compter comme humain de l'organisation, couvert par `@all`.

#### Scenario: personne couverte par @all
- **GIVEN** `/.permissions` donne `@all: read` et la brique rend la personne `zoe`, absente de tous les fichiers de `.org/`
- **WHEN** zoé clone
- **THEN** elle reçoit les droits accordés à `@all`

#### Scenario: réponse mal formée traitée comme un refus
- **WHEN** la brique rend la personne `Alice`, la personne `agent-brain`, l'agent désigné par son email `agent-brain` (aucun `@`) ou `a@b@acme.test` (deux `@`), ou l'agent désigné par son identifiant `brain`
- **THEN** la passerelle répond HTTP 401

### Requirement: Agents reconnus par le cœur
Quand la brique rend un agent, la passerelle SHALL le chercher dans `.org/agents.yaml` à la tête de `main` lue par la requête, selon le type reçu seulement : un agent désigné par son email parmi les clés de la table, jamais parmi ses valeurs ; un agent désigné par son identifiant parmi les valeurs, jamais parmi ses clés. Trouvé, l'identité est l'identifiant de la table, de type agent. Absent, la passerelle MUST répondre HTTP 401, comme pour un jeton refusé.

#### Scenario: agent déclaré
- **GIVEN** `.org/agents.yaml` associe `brain-reader@acme-ci.iam.gserviceaccount.com` à `agent-brain`
- **WHEN** la brique rend l'agent désigné par son email `brain-reader@acme-ci.iam.gserviceaccount.com`, ou l'agent désigné par son identifiant `agent-brain`
- **THEN** l'identité est l'agent `agent-brain`

#### Scenario: email qui imite un identifiant d'agent
- **GIVEN** le fournisseur `oidc` est actif avec un émetteur autre que Google, et `.org/agents.yaml` associe `brain-reader@acme-ci.iam.gserviceaccount.com` à `agent-brain`
- **WHEN** un jeton valide sans `hd` dont le champ `email` vaut `agent-brain` est présenté
- **THEN** le fournisseur `oidc` refuse le jeton, car cet email n'a pas exactement un `@`, et la passerelle répond HTTP 401
- **AND** si une brique rendait malgré tout l'agent désigné par son email `agent-brain`, le cœur ne le chercherait que parmi les clés de la table, ne le trouverait pas, et répondrait HTTP 401 : le porteur ne devient pas `agent-brain`

#### Scenario: agent retiré de la table
- **GIVEN** un super-admin retire `agent-brain` de `.org/agents.yaml`
- **WHEN** l'agent lance `git fetch` avec un jeton accepté par la brique
- **THEN** la passerelle répond HTTP 401

### Requirement: Jeton invisible du reste du produit
La résolution des droits, la vue filtrée et le contrôle du push SHALL dépendre seulement de l'identité rendue par la brique. Ils MUST NOT lire le jeton. Le jeton MUST NOT être transmis à josh-proxy ni au dépôt amont, ni écrit dans le journal.

#### Scenario: même identité, même vue, quel que soit le fournisseur
- **GIVEN** le même dépôt à la même tête
- **WHEN** alice clone une fois à travers une instance en `dev` avec le jeton `alice`, et une fois à travers une instance en `oidc` avec un jeton valide de `alice@acme.test`
- **THEN** les deux clones ont les mêmes fichiers et les mêmes identifiants de commit

### Requirement: Choix du fournisseur d'identité
Une instance SHALL utiliser un seul fournisseur, choisi par `IDENTITY_PROVIDER` : `oidc` si la variable est absente, sinon sa valeur, qui MUST être exactement `oidc` ou `dev`. Toute autre valeur, variante de casse ou espace compris, MUST arrêter le processus avec `configuration invalide : IDENTITY_PROVIDER doit valoir oidc ou dev`.

#### Scenario: variable absente
- **GIVEN** `IDENTITY_PROVIDER` n'est pas défini
- **WHEN** le conteneur démarre
- **THEN** le fournisseur actif est `oidc`

#### Scenario: valeur approchante refusée
- **GIVEN** `IDENTITY_PROVIDER=Dev`, ou `IDENTITY_PROVIDER=test`
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et le message `configuration invalide : IDENTITY_PROVIDER doit valoir oidc ou dev`

### Requirement: Fournisseur dev, le jeton est l'identifiant
Avec le fournisseur `dev`, le jeton SHALL être l'identifiant lui-même, pris tel quel, sans mise en minuscules ni retrait d'espaces. S'il est conforme à `^[a-z0-9][a-z0-9._-]*$`, le fournisseur rend un agent désigné par son identifiant quand il commence par `agent-`, une personne sinon ; tout autre jeton, vide compris, MUST être refusé. Il ne rend jamais d'agent désigné par son email, ni « indisponible ». Il ne fait aucun autre contrôle.

#### Scenario: personne
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** alice lance `git clone` avec n'importe quel nom d'utilisateur et `alice` comme mot de passe
- **THEN** le clone réussit avec l'identité humaine `alice` et ses droits

#### Scenario: identifiant non conforme
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** un client présente `Alice`, `élodie`, ` alice` ou un jeton d'identité Google comme mot de passe
- **THEN** la passerelle répond HTTP 401

#### Scenario: agent soumis à sa déclaration
- **GIVEN** le fournisseur `dev` est actif et `.org/agents.yaml` associe un compte à `agent-brain` seulement
- **WHEN** un client présente `agent-brain`, puis `agent-inconnu`
- **THEN** le premier obtient l'identité `agent-brain`, le second reçoit HTTP 401

#### Scenario: n'importe qui peut prendre n'importe quelle identité
- **GIVEN** le fournisseur `dev` est actif et `etienne` est super-admin
- **WHEN** n'importe quel client qui joint l'instance présente `etienne`
- **THEN** il obtient les droits de super-admin d'etienne ; c'est la raison des garde-fous du fournisseur `dev`

### Requirement: Fournisseur dev jamais implicite
Le fournisseur `dev` MUST NOT être choisi par défaut, ni par repli quand le fournisseur `oidc` est mal configuré ou que le fournisseur d'identité est injoignable. Il SHALL être actif seulement si `IDENTITY_PROVIDER` vaut exactement `dev`. Avec `dev`, la présence d'une variable `OIDC_*` MUST arrêter le démarrage avec `configuration invalide : variables OIDC_* interdites avec IDENTITY_PROVIDER=dev : <noms>`, pour qu'une configuration de production basculée par erreur ne démarre pas.

#### Scenario: configuration oidc incomplète
- **GIVEN** `IDENTITY_PROVIDER` n'est pas défini et `OIDC_CLIENT_ID` est absent
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec `configuration invalide : OIDC_CLIENT_ID est obligatoire`, sans basculer vers `dev`

#### Scenario: fournisseur d'identité injoignable
- **GIVEN** le fournisseur `oidc` est actif et Google ne répond pas
- **WHEN** alice présente `alice` comme mot de passe
- **THEN** `/ready` répond HTTP 503 et la requête d'alice reçoit HTTP 401, car `alice` n'a pas la forme d'un jeton d'identité et se refuse sans joindre Google ; aucun repli vers `dev` n'a lieu
- **AND** un jeton d'identité bien formé présenté au même moment reçoit HTTP 503 (réponse « indisponible »), jamais l'identité que `dev` lui donnerait

#### Scenario: configuration de production basculée sur dev par erreur
- **GIVEN** une configuration `oidc` complète, avec `OIDC_CLIENT_ID` et `OIDC_CLIENT_SECRET`, dans laquelle `IDENTITY_PROVIDER` a été changé en `dev`
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et `configuration invalide : variables OIDC_* interdites avec IDENTITY_PROVIDER=dev : OIDC_CLIENT_ID, OIDC_CLIENT_SECRET`, sans servir aucune requête

### Requirement: Fournisseur dev signalé
Avec le fournisseur `dev`, la passerelle MUST écrire au démarrage, sur la sortie d'erreur et dans le journal (une ligne JSON de démarrage), l'avertissement `ATTENTION : fournisseur d'identité dev actif : le mot de passe est pris pour l'identité, n'importe qui peut se faire passer pour n'importe qui ; ne jamais exposer cette instance à un réseau non maîtrisé`. Chaque ligne de journal d'opération MUST porter `fournisseur` à `dev`.

#### Scenario: démarrage en dev
- **GIVEN** `IDENTITY_PROVIDER=dev`
- **WHEN** le conteneur démarre
- **THEN** la sortie d'erreur contient l'avertissement en entier
- **AND** le journal (sortie standard) contient une ligne JSON de démarrage qui porte `fournisseur` à `dev` et l'avertissement en entier

#### Scenario: rappel à chaque opération
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** bob lance `git fetch`
- **THEN** la ligne de journal de l'opération porte `fournisseur` à `dev`

### Requirement: Fournisseur dev documenté comme dangereux
La documentation du fournisseur `dev` MUST dire : qu'il sert seulement au développement, aux démonstrations locales et à la construction de la CLI ; que quiconque joint l'instance peut y prendre n'importe quelle identité, super-admin compris, sans expiration ; qu'une instance en `dev` ne doit jamais être exposée à un réseau que l'on ne maîtrise pas ; et qu'elle ne doit jamais pointer vers un dépôt qui contient des données réelles ou sensibles.

#### Scenario: documentation de déploiement
- **WHEN** on lit la section de la documentation qui présente `IDENTITY_PROVIDER=dev`
- **THEN** elle contient ces quatre avertissements avant tout exemple de commande

### Requirement: Jeton présenté par git
Pour toute opération Git, quel que soit le fournisseur, la passerelle SHALL lire le jeton dans le mot de passe de l'authentification HTTP Basic, ignorer le nom d'utilisateur (contrôle 18) et remettre le jeton à la brique. Sans identifiants, ou sur un refus de la brique ou du cœur, elle MUST répondre HTTP 401 avec `WWW-Authenticate: Basic realm="git-acl"` (qui demande à `git` un nom et un mot de passe), sans dire quel contrôle a échoué ; sur « indisponible », HTTP 503 sans cet en-tête.

#### Scenario: clone sans jeton (29)
- **WHEN** zoé lance `git clone https://git.acme.test/company-brain.git` sans identifiants enregistrés
- **THEN** la passerelle répond HTTP 401 et `git` demande un nom d'utilisateur et un mot de passe

#### Scenario: clone avec jeton en mot de passe (26)
- **WHEN** bob saisit n'importe quel nom d'utilisateur et colle son jeton comme mot de passe
- **THEN** le clone réussit avec l'identité `bob`

### Requirement: Seule preuve d'identité acceptée (fournisseur oidc)
Avec le fournisseur `oidc`, la passerelle SHALL accepter comme seule preuve d'identité un jeton d'identité signé par l'émetteur configuré (`OIDC_ISSUER`). Elle MUST NOT accepter de mot de passe, de clé SSH, de jeton GitHub ni de jeton d'accès OAuth (jeton qui donne accès à des services Google, distinct du jeton d'identité). Quel que soit le fournisseur, elle MUST NOT posséder de clé de signature propre.

#### Scenario: jeton d'accès Google refusé
- **GIVEN** le fournisseur `oidc` est actif
- **WHEN** bob présente comme mot de passe un jeton d'accès Google (`ya29.…`) et non un jeton d'identité, puis lance `git clone https://git.acme.test/company-brain.git`
- **THEN** la passerelle répond HTTP 401 et `git` affiche `Authentication failed`

### Requirement: Contrôle de l'émetteur (fournisseur oidc)
Avec le fournisseur `oidc`, le processus MUST s'arrêter avec un code non nul et un message `configuration invalide : …` qui nomme la variable et la valeur en cause si l'émetteur n'est pas une adresse https (contrôle 1) ou si le champ `issuer` de son document de découverte (`/.well-known/openid-configuration`) diffère de l'émetteur configuré (contrôle 2). Émetteur injoignable : panne de réseau ; jeton bien formé alors « indisponible » (503).

#### Scenario: émetteur en http (25)
- **GIVEN** `OIDC_ISSUER=http://idp.acme.test`
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et le message `configuration invalide : OIDC_ISSUER doit être en https : http://idp.acme.test`

#### Scenario: découverte incohérente (24)
- **GIVEN** le document de découverte de l'émetteur configuré annonce un autre `issuer`
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un message `configuration invalide : …` qui cite l'émetteur annoncé et l'émetteur attendu

#### Scenario: émetteur injoignable au démarrage
- **GIVEN** le fournisseur d'identité ne répond pas
- **WHEN** le conteneur démarre
- **THEN** le processus reste en vie, `/ready` répond HTTP 503, et l'instance devient prête sans redémarrage dès que le fournisseur répond
- **AND** d'ici là, un `git clone` avec un jeton d'identité bien formé reçoit HTTP 503, pas HTTP 401

### Requirement: Clés publiques du fournisseur (fournisseur oidc)
Le fournisseur `oidc` SHALL lire les clés publiques du fournisseur d'identité à l'adresse `jwks_uri` du document de découverte, qui MUST être en https, les garder en mémoire, et les recharger quand un jeton désigne un identifiant de clé (`kid`) inconnu (contrôle 3). Un jeton dont la clé reste introuvable après un rechargement réussi MUST être refusé. Si le rechargement échoue parce que l'adresse des clés ne répond pas, le fournisseur MUST rendre « indisponible » (HTTP 503), jamais un refus.

#### Scenario: rotation des clés (21, 22)
- **GIVEN** la passerelle a en mémoire la clé A du fournisseur
- **WHEN** le fournisseur publie une clé B et signe le jeton d'alice avec B
- **THEN** la passerelle recharge les clés et accepte le jeton

#### Scenario: clé inconnue (16)
- **WHEN** un jeton signé par une clé que le fournisseur ne publie pas est présenté
- **THEN** il est refusé avec HTTP 401

#### Scenario: rotation pendant une panne de l'adresse des clés
- **GIVEN** la passerelle a en mémoire la clé A, le fournisseur signe désormais avec une clé B, et l'adresse des clés ne répond pas
- **WHEN** alice présente un jeton signé avec B, puis bob un jeton valide signé avec A
- **THEN** alice reçoit HTTP 503 et son jeton reste enregistré chez elle ; bob est accepté, sa clé étant déjà en mémoire

### Requirement: Algorithme et signature (fournisseur oidc)
Seul l'algorithme de signature RS256 (signature RSA avec empreinte SHA-256, celui de Google) SHALL être accepté ; `none` et les signatures HMAC (à clé partagée) MUST être refusés (contrôle 4). La signature MUST être valide pour la clé que désigne le jeton (contrôle 5).

#### Scenario: jeton sans signature (17)
- **WHEN** un jeton d'en-tête `alg: none` est présenté
- **THEN** il est refusé avec HTTP 401

#### Scenario: confusion d'algorithme (18)
- **WHEN** un jeton signé en HMAC avec la clé publique du fournisseur comme secret est présenté
- **THEN** il est refusé avec HTTP 401

#### Scenario: contenu modifié après signature (19, 23)
- **WHEN** un jeton d'alice dont l'email a été remplacé par `carole@acme.test` est présenté, ou un jeton signé par une autre clé portant un `kid` connu
- **THEN** il est refusé avec HTTP 401

### Requirement: Émetteur et destinataire du jeton (fournisseur oidc)
Le champ `iss` MUST être égal à l'émetteur configuré ; la valeur `accounts.google.com` (sans https) SHALL aussi être acceptée si et seulement si l'émetteur configuré est Google (contrôle 6). Le champ `aud` MUST contenir une valeur unique, égale à `OIDC_CLIENT_ID` (jeton obtenu par la page de connexion) ou à `PUBLIC_URL` (jeton d'agent) (contrôle 7).

#### Scenario: émetteur étranger (13)
- **WHEN** un jeton dont `iss` vaut `https://evil.example` est présenté
- **THEN** il est refusé avec HTTP 401

#### Scenario: destinataire étranger ou multiple (11, 12)
- **WHEN** un jeton dont `aud` vaut `autre-appli`, ou `[OIDC_CLIENT_ID, "autre-appli"]`, est présenté
- **THEN** il est refusé avec HTTP 401

### Requirement: Dates du jeton (fournisseur oidc)
Le jeton MUST être refusé si `exp` est dépassé de plus de 60 secondes (tolérance pour les horloges décalées) (contrôle 8), si `iat` est dans le futur de plus de 60 secondes (contrôle 9), ou si `exp - iat` dépasse 3600 secondes (contrôle 10). Ces trois valeurs sont fixes.

#### Scenario: jeton expiré (8, 28)
- **GIVEN** alice a obtenu son jeton il y a 1 h 05
- **WHEN** elle lance `git pull`
- **THEN** la passerelle répond HTTP 401 et `git` affiche `Authentication failed`

#### Scenario: durée de vie excessive ou émission future (9, 10)
- **WHEN** un jeton valable 30 jours, ou émis dans une heure, est présenté
- **THEN** il est refusé avec HTTP 401

### Requirement: Nonce de la connexion navigateur (fournisseur oidc)
Pour un jeton reçu au retour de la connexion navigateur, le champ `nonce` MUST être égal à celui que la passerelle a placé dans le cookie de cette connexion (contrôle 11). Un jeton présenté à `git` n'est pas soumis à ce contrôle.

#### Scenario: nonce d'une autre session (14)
- **WHEN** le retour de connexion apporte un jeton dont le `nonce` diffère de celui du cookie
- **THEN** la page affiche `connexion refusée : nonce différent` avec HTTP 401 et aucun jeton n'est affiché

### Requirement: Email présent et vérifié (fournisseur oidc)
Le champ `email` MUST être présent (contrôle 12) et `email_verified` MUST valoir vrai, sous forme de booléen `true` ou de chaîne `"true"` (contrôle 13). L'email SHALL être mis en minuscules avant tout autre usage.

#### Scenario: email absent ou non vérifié (5, 6)
- **WHEN** un jeton sans `email`, ou avec `email_verified: false`, est présenté
- **THEN** il est refusé avec HTTP 401

### Requirement: Reconnaissance d'un agent (fournisseur oidc)
Si `hd` est absent, le fournisseur `oidc` SHALL rendre l'agent désigné par l'email du jeton, à condition que cet email ait exactement un `@` et, quand l'émetteur configuré est Google, finisse par `.gserviceaccount.com` ; sinon il MUST refuser le jeton. Il MUST NOT rendre un agent désigné par son identifiant. Le cœur vérifie ensuite la déclaration dans `.org/agents.yaml` (« Agents reconnus par le cœur ») : les deux moitiés forment le contrôle 14.

#### Scenario: agent déclaré (20, 27)
- **GIVEN** `.org/agents.yaml` associe `brain-reader@acme-ci.iam.gserviceaccount.com` à `agent-brain`
- **WHEN** l'agent présente un jeton de ce compte de service, de destinataire `https://git.acme.test`, à `git clone`
- **THEN** le clone réussit avec l'identité `agent-brain`

#### Scenario: compte de service non déclaré ou compte Gmail (4, 15)
- **GIVEN** l'émetteur configuré est Google
- **WHEN** un jeton sans `hd` est présenté pour `intrus@autre.iam.gserviceaccount.com` ou pour `mallory@gmail.com`
- **THEN** il est refusé avec HTTP 401 : le premier par le cœur (compte non déclaré), le second par le fournisseur `oidc`

#### Scenario: compte personnel déclaré par erreur comme agent
- **GIVEN** l'émetteur configuré est Google et `.org/agents.yaml` associe `robot@gmail.com` à `agent-robot` (le fichier est valide)
- **WHEN** un jeton de `robot@gmail.com` est présenté
- **THEN** il est refusé avec HTTP 401, car un agent doit être un compte de service

### Requirement: Jeton d'un agent (fournisseur oidc)
La documentation SHALL dire comment un agent obtient un jeton accepté : un jeton d'identité de son compte de service, de destinataire `PUBLIC_URL`, qui contient l'email (chez Google, l'email n'est inclus que sur demande). Limite : les moyens documentés ne sont vérifiés qu'avec le faux fournisseur du banc `tests/idp/`, pas avec le vrai Google.

#### Scenario: moyens documentés
- **WHEN** on lit la documentation destinée aux agents
- **THEN** elle donne `gcloud auth print-identity-token --audiences=https://git.acme.test --include-email` (outil en ligne de commande de Google)
- **AND** pour un programme qui tourne sur une machine Google, l'appel au serveur de métadonnées (service local qui délivre les jetons de la machine) avec `audience=https://git.acme.test&format=full`

#### Scenario: jeton sans email refusé
- **GIVEN** un agent déclaré demande son jeton sans `--include-email`
- **WHEN** il le présente à `git clone`
- **THEN** il est refusé avec HTTP 401 (contrôle 12), et la documentation indique l'option manquante

### Requirement: Reconnaissance d'une personne (fournisseur oidc)
Si `hd` est présent, `hd` en minuscules MUST être égal à `ORG_DOMAIN` (contrôle 15) et le domaine de l'email MUST être égal à `ORG_DOMAIN` (contrôle 16). L'identifiant rendu SHALL être la partie de l'email avant `@`, en minuscules ; il MUST correspondre à l'expression régulière `^[a-z0-9][a-z0-9._-]*$` (minuscule ou chiffre au début, puis minuscules, chiffres, points, tirets ou soulignés : `alice` valide, `élodie` invalide) et MUST NOT commencer par `agent-` (contrôle 17).

#### Scenario: identité valide (1, 2)
- **WHEN** alice présente un jeton dont `email` vaut `Alice@acme.test` et `hd` vaut `acme.test`
- **THEN** son identité est l'humain `alice`

#### Scenario: domaine étranger ou secondaire (3, 7)
- **WHEN** un jeton dont `hd` vaut `evil.test`, ou dont `hd` vaut `acme.test` mais l'email `alice@acme-labs.test`, est présenté
- **THEN** il est refusé avec HTTP 401

#### Scenario: humain au nom réservé aux agents
- **WHEN** `agent-brain@acme.test`, compte Workspace humain, présente un jeton valide
- **THEN** il est refusé avec HTTP 401, pour qu'aucun humain ne puisse prendre l'identité d'un agent

### Requirement: Page de connexion (fournisseur oidc)
Avec le fournisseur `oidc`, `GET /` SHALL envoyer une personne non connectée vers le fournisseur par le parcours « code d'autorisation avec PKCE ». Au retour, la passerelle MUST vérifier `state`, échanger le code avec le vérificateur PKCE, vérifier le jeton, puis afficher l'identifiant, l'heure d'expiration, le jeton et la commande de clone, avec `Cache-Control: no-store, private` (ni le navigateur ni un intermédiaire ne garde la page ; capacité `image-deployable`).

#### Scenario: connexion réussie (1)
- **GIVEN** alice ouvre `https://git.acme.test/` et se connecte avec son compte `alice@acme.test`
- **WHEN** Google la renvoie sur `https://git.acme.test/auth/callback`
- **THEN** la page affiche `alice`, l'heure d'expiration, son jeton et `git clone https://git.acme.test/company-brain.git`, avec la consigne de coller le jeton comme mot de passe
- **AND** le cookie de connexion est supprimé

#### Scenario: state différent
- **WHEN** le retour de connexion porte un `state` différent de celui du cookie, ou arrive sans cookie
- **THEN** la page répond HTTP 400 `connexion refusée : state différent` et n'échange pas le code

### Requirement: Cookie de connexion (fournisseur oidc)
Les trois valeurs aléatoires d'une connexion MUST être gardées dans un seul cookie : `state`, `nonce` et le vérificateur PKCE. Ce cookie MUST porter le préfixe `__Host-`, les attributs `HttpOnly`, `Secure` et `SameSite=Lax`, et une durée de 10 min. Il MUST être supprimé au retour de connexion, réussi ou non. La passerelle ne garde aucune autre trace de la connexion.

#### Scenario: cookie posé au départ vers Google
- **WHEN** alice ouvre `https://git.acme.test/`
- **THEN** la réponse pose un cookie `__Host-…` `HttpOnly`, `Secure`, `SameSite=Lax`, de 10 min, qui contient `state`, `nonce` et le vérificateur, puis la renvoie vers Google

### Requirement: Jeton non révocable et renouvellement manuel (fournisseur oidc)
Un jeton accepté SHALL rester accepté jusqu'à son expiration (au plus 1 h), même si la personne quitte l'organisation entre-temps, puisque la passerelle ne garde aucun état. Après expiration, la personne MUST repasser par la page de connexion ; les droits, eux, sont recalculés à chaque opération Git. Hypothèse, hors du contrôle du produit : un compte suspendu chez Google ne peut plus obtenir de nouveau jeton.

#### Scenario: départ pendant la validité du jeton
- **GIVEN** le compte Google de julien est suspendu à 10 h 00, alors que son jeton expire à 10 h 40
- **WHEN** julien lance `git pull` à 10 h 20
- **THEN** l'opération est acceptée avec ses droits actuels
- **AND** à 10 h 42 ce même jeton est refusé avec HTTP 401
