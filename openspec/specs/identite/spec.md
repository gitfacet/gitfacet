# identite — spécification

> **Spécification canonique** (source de vérité). Issue de `openspec/changes/mvp-phase-1/specs/identite/spec.md`, consolidée le 9 décembre 2026 avec les décisions de [`docs/adr/`](../../../docs/adr/README.md) (ADR-001 : agents hors périmètre ; ADR-005 : authentification duale `dev` / OIDC) et le code de `server/crates/gateway/src/identity.rs`. Changements par rapport à la proposition : plus d'agents ni de `.org/agents.yaml` ; plus de page de connexion web (la connexion passe par la CLI `gfct`, capacité `cli`) ; émetteur OIDC générique (Clerk, Google, autre) au lieu de Google seul ; en `dev`, l'identité est le nom d'utilisateur HTTP Basic. État d'implémentation : en place dans `server/` (fournisseurs `dev` et `oidc`, découverte RFC 9728).

## Purpose

Définir comment la passerelle git-acl établit qui fait une opération Git, sans secret de signature propre ni état. L'identité est une brique interchangeable derrière une interface unique : la passerelle lui remet les identifiants HTTP reçus de `git` et lui pose une seule question, « qui a fait cette requête ? ». Deux fournisseurs existent : `dev` pour le banc E2E hermétique et le développement local, `oidc` pour tout déploiement réel (Railway).

Termes : la **brique d'identité** reconnaît le porteur d'une requête ; un **fournisseur** (`dev` ou `oidc`) en est une implémentation, choisie par `IDENTITY_PROVIDER`. **« Indisponible »** veut dire que la brique ne peut pas trancher parce qu'un service dont elle dépend ne répond pas. Le **cœur** est le reste de la passerelle (droits, vue, push). HTTP Basic est la façon standard dont `git` envoie un nom d'utilisateur et un mot de passe. OIDC (OpenID Connect) est le protocole standard de connexion d'entreprise ; l'**émetteur** est l'adresse officielle du fournisseur d'identité (`OIDC_ISSUER`) ; un **jeton d'identité** est un texte signé par lui au format JWT, qui porte notamment `iss` (émetteur), `aud` (destinataire), `exp` (expiration), `iat` (émission), `email`, `email_verified`, `hd` (domaine Google Workspace) et, chez Clerk, `org_id`. La **découverte RFC 9728** est un document public, à l'adresse `/.well-known/oauth-protected-resource`, qui dit à un client quel émetteur utiliser pour accéder à la passerelle. Codes HTTP cités : 401 non authentifié, 404 introuvable, 503 service indisponible.

## Requirements

### Requirement: Interface de la brique d'identité
Pour chaque requête Git, la passerelle SHALL poser une seule question à la brique d'identité, avec pour seules entrées le nom d'utilisateur et le mot de passe HTTP Basic. La brique MUST rendre une seule de trois réponses : une personne (identifiant), un refus (HTTP 401 avec `WWW-Authenticate: Basic`), ou « indisponible » (HTTP 503 **sans** `WWW-Authenticate`, sans repli vers un autre fournisseur). La brique MUST NOT décider d'aucun droit ni lire le dépôt : groupes, `@all` et super-admins restent dans le cœur. Le motif d'un refus va au journal, jamais au client.

#### Scenario: refus de la brique (L01, L02)
- **WHEN** une requête arrive sans en-tête `Authorization`, ou avec un identifiant invalide
- **THEN** la passerelle répond HTTP 401 avec `WWW-Authenticate: Basic`, et le cœur ne lit ni les droits ni la vue

#### Scenario: fournisseur d'identité en panne, jeton gardé
- **GIVEN** le fournisseur `oidc` est actif et l'adresse des clés publiques de l'émetteur ne répond plus au moment où la brique doit les recharger
- **WHEN** alice lance `git fetch` avec un jeton bien formé
- **THEN** la passerelle répond HTTP 503 sans `WWW-Authenticate` ; `git` n'efface pas le jeton enregistré (il ne le fait qu'après un 401)

### Requirement: Forme de l'identité rendue
La brique SHALL rendre un identifiant de personne conforme à `^[a-z0-9][a-z0-9._-]*$` (minuscule ou chiffre au début, puis minuscules, chiffres, points, tirets ou soulignés) et ne commençant pas par `agent-` (préfixe réservé, agents hors périmètre). Toute autre valeur MUST être traitée comme un refus. Toute personne rendue SHALL être couverte par `@all`.

#### Scenario: identifiants refusés (L02)
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** un client se présente comme `""`, `Alice`, `élodie`, `../bad` ou `agent-ci`
- **THEN** la passerelle répond HTTP 401

### Requirement: Nom tiré de l'annuaire
La brique SHALL rendre, en plus de l'identifiant calculé, l'émetteur du jeton (`iss`), le sujet (`sub`) et l'email s'il est vérifié. Le fournisseur `dev` ne rend pas d'émetteur : son identifiant est pris tel quel. From the required directory `.org/users.yaml` of the state at the last head seen (ADR-012), la passerelle SHALL retenir comme nom, dans l'ordre : le nom de l'entrée dont (`iss`, `sub`) correspond ; sinon le nom de l'entrée sans `sub` dont l'email vaut l'email vérifié (liaison en attente, signalée au journal avec le `sub` à ajouter) ; sinon l'identifiant calculé. Si cet identifiant calculé est déclaré dans l'annuaire pour une autre personne, la passerelle MUST répondre HTTP 403 : un autre compte n'hérite jamais des droits d'un nom attribué. A state without a directory is invalid: the gateway answers 503 and never falls back to the derived name.

#### Scenario: même email local, autre compte
- **GIVEN** l'annuaire lie `etienne` au `sub` `user_1` de l'émetteur de la passerelle
- **WHEN** un jeton valide de `etienne@gmail.com` avec le `sub` `user_7` clone le dépôt
- **THEN** la passerelle répond HTTP 403 « identité non reconnue »

#### Scenario: changement d'email
- **GIVEN** l'annuaire lie `etienne` au `sub` `user_1`
- **WHEN** la même personne, devenue `e.dejoie@acme.test` chez le fournisseur, clone le dépôt
- **THEN** elle reçoit la vue d'etienne

#### Scenario: personne absente de l'annuaire
- **WHEN** zoe, qui n'est pas déclarée, clone le dépôt avec un jeton valide
- **THEN** elle reçoit la vue de `@all` seulement

### Requirement: Identifiants invisibles du reste du produit
La résolution des droits, la vue filtrée et le contrôle du push SHALL dépendre seulement du nom retenu (identifiant rendu par la brique, ou nom de l'annuaire). Le mot de passe (jeton) MUST NOT être transmis à josh-proxy ni au dépôt amont, ni écrit dans le journal.

#### Scenario: même identité, même vue, quel que soit le fournisseur
- **GIVEN** le même dépôt à la même tête
- **WHEN** alice clone une fois à travers une instance en `dev` et une fois à travers une instance en `oidc` avec un jeton valide de `alice@acme.test`
- **THEN** les deux clones ont les mêmes fichiers et les mêmes identifiants de commit

### Requirement: Choix du fournisseur d'identité
Une instance SHALL utiliser un seul fournisseur, choisi par `IDENTITY_PROVIDER` : `oidc` si la variable est absente, sinon sa valeur, qui MUST être exactement `oidc` ou `dev`. Toute autre valeur MUST arrêter le processus avec un code non nul.

#### Scenario: valeur approchante refusée
- **GIVEN** `IDENTITY_PROVIDER=Dev`, ou `IDENTITY_PROVIDER=test`
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul et un message qui cite `IDENTITY_PROVIDER`

### Requirement: Fournisseur dev, réservé au banc E2E et au développement local
Avec le fournisseur `dev`, l'identité SHALL être le nom d'utilisateur HTTP Basic, pris tel quel, sans aucune vérification ; le mot de passe est ignoré. Le banc E2E envoie `Authorization: Basic <user>:<user>`. Un nom non conforme à la forme de l'identité MUST être refusé (HTTP 401). `dev` ne rend jamais « indisponible ». Il SHALL servir uniquement au banc E2E hermétique (`tests/e2e/`), au développement local et aux démonstrations sur un réseau maîtrisé : quiconque joint l'instance peut y prendre n'importe quelle identité, super-admin compris.

#### Scenario: identité du banc
- **GIVEN** le fournisseur `dev` est actif
- **WHEN** le banc lance `git clone http://claire:claire@passerelle/acme/company-brain.git`
- **THEN** le clone réussit avec l'identité `claire` et ses droits

#### Scenario: n'importe qui peut prendre n'importe quelle identité
- **GIVEN** le fournisseur `dev` est actif et `etienne` est super-admin
- **WHEN** n'importe quel client qui joint l'instance se présente comme `etienne`
- **THEN** il obtient les droits de super-admin d'etienne ; c'est la raison des exigences suivantes

### Requirement: Fournisseur dev jamais implicite
Le fournisseur `dev` MUST NOT être choisi par défaut, ni par repli quand `oidc` est mal configuré ou que l'émetteur est injoignable. Avec `dev`, la présence d'une variable `OIDC_*` ou de `ORG_DOMAIN` MUST arrêter le démarrage avec un message qui les nomme, pour qu'une configuration de production basculée par erreur ne démarre pas. Une instance de production (Railway) MUST NOT tourner en `dev` (capacité `image-deployable`).

#### Scenario: configuration de production basculée sur dev par erreur
- **GIVEN** une configuration `oidc` complète dans laquelle `IDENTITY_PROVIDER` a été changé en `dev`
- **WHEN** le conteneur démarre
- **THEN** le processus s'arrête avec un code non nul, sans servir aucune requête

#### Scenario: émetteur injoignable
- **GIVEN** le fournisseur `oidc` est actif et l'émetteur ne répond pas
- **WHEN** une requête arrive avec un jeton bien formé
- **THEN** elle reçoit HTTP 503, jamais l'identité que `dev` lui donnerait

### Requirement: Fournisseur dev signalé
Avec le fournisseur `dev`, la passerelle MUST écrire au démarrage, dans le journal, un avertissement qui dit que l'identité est le nom d'utilisateur HTTP Basic, sans vérification, et que l'instance ne doit jamais être exposée en production. Chaque ligne de journal d'opération MUST porter le nom du fournisseur actif.

#### Scenario: démarrage en dev
- **WHEN** le conteneur démarre avec `IDENTITY_PROVIDER=dev`
- **THEN** le journal contient l'avertissement et le nom du fournisseur `dev`

### Requirement: Jeton présenté par git (fournisseur oidc)
Avec le fournisseur `oidc`, la passerelle SHALL lire le jeton d'identité dans le mot de passe HTTP Basic et ignorer le nom d'utilisateur. Elle MUST accepter comme seule preuve un jeton d'identité signé par l'émetteur configuré : ni mot de passe, ni clé SSH, ni jeton GitHub, ni jeton d'accès OAuth. Elle MUST NOT posséder de clé de signature propre.

#### Scenario: jeton fourni par la CLI
- **GIVEN** alice s'est connectée avec `gfct auth login --url https://git.acme.test` (capacité `cli`)
- **WHEN** elle lance `git clone https://git.acme.test/acme/company-brain.git`
- **THEN** `git` obtient le jeton par l'assistant d'identifiants de `gfct` et le clone réussit avec l'identité `alice`

### Requirement: Émetteur et clés publiques (fournisseur oidc)
L'émetteur `OIDC_ISSUER` MUST être en https. Au démarrage, la passerelle SHALL lire `<émetteur>/.well-known/openid-configuration` ; si le champ `issuer` annoncé diffère de l'émetteur configuré, le processus MUST s'arrêter. Les clés publiques (`jwks_uri`) SHALL être gardées en mémoire et rechargées quand un jeton désigne un identifiant de clé (`kid`) inconnu, au plus toutes les 30 secondes. Émetteur injoignable : le processus reste en vie, `/ready` répond 503, et un jeton bien formé reçoit « indisponible » (503), jamais un refus.

#### Scenario: émetteur injoignable au démarrage
- **GIVEN** l'émetteur ne répond pas
- **WHEN** le conteneur démarre
- **THEN** le processus reste en vie, `/ready` répond HTTP 503, et l'instance devient prête sans redémarrage dès que l'émetteur répond

#### Scenario: rotation des clés
- **GIVEN** la passerelle a en mémoire la clé A de l'émetteur
- **WHEN** l'émetteur publie une clé B et signe le jeton d'alice avec B
- **THEN** la passerelle recharge les clés et accepte le jeton

### Requirement: Contrôles du jeton (fournisseur oidc)
Un jeton MUST être refusé (HTTP 401) sauf si tous ces contrôles réussissent : algorithme RS256 seul (`none` et HMAC refusés) ; signature valide pour la clé désignée ; `iss` égal à l'émetteur ; `aud` unique et présent dans `OIDC_AUDIENCES` ; `exp` non dépassé de plus de 60 s ; `iat` pas dans le futur de plus de 60 s ; durée de vie `exp - iat` d'au plus `OIDC_MAX_LIFETIME_SECS` (défaut `86400` s / 24 h) ; `email` présent et `email_verified` vrai ; `hd`, s'il est présent, égal à `ORG_DOMAIN` (obligatoire avec Google) ; email du domaine `ORG_DOMAIN` ; si `OIDC_ORG_ID` est défini, `org_id` égal à cette valeur. L'identifiant rendu SHALL être la partie de l'email avant `@`, en minuscules, soumise à l'exigence « Forme de l'identité rendue ».

#### Scenario: identité valide
- **WHEN** alice présente un jeton dont `email` vaut `Alice@acme.test`, `email_verified` vrai, avec `ORG_DOMAIN=acme.test`
- **THEN** son identité est `alice`

#### Scenario: jetons refusés
- **WHEN** un jeton signé `alg: none`, un jeton expiré depuis 5 minutes, un jeton dont `aud` vaut `[client-cli, autre-appli]`, ou un jeton d'un email `alice@acme-labs.test` est présenté
- **THEN** chacun est refusé avec HTTP 401

#### Scenario: organisation Clerk étrangère
- **GIVEN** `OIDC_ORG_ID=org_acme`
- **WHEN** un jeton valide dont `org_id` vaut `org_autre` est présenté
- **THEN** il est refusé avec HTTP 401

### Requirement: Découverte pour la CLI (RFC 9728)
Avec le fournisseur `oidc`, `GET /.well-known/oauth-protected-resource` SHALL répondre sans authentification un document JSON qui contient `resource` (l'adresse publique de la passerelle, `PUBLIC_URL` ou déduite de la requête), `authorization_servers` (`[OIDC_ISSUER]`) et, s'ils sont configurés, `gitfacet_cli_client_id` (`OIDC_CLI_CLIENT_ID`, client OAuth public de la CLI) et `gitfacet_cli_client_secret` (`OIDC_CLI_CLIENT_SECRET`, seulement pour un client « application de bureau » dont le secret n'est pas confidentiel). Le client de la CLI MUST figurer dans `OIDC_AUDIENCES`, puisque le jeton qu'il obtient porte `aud` = son identifiant. Avec `dev`, cette adresse MUST répondre HTTP 404.

#### Scenario: découverte en oidc
- **GIVEN** `OIDC_ISSUER=https://clerk.acme.test`, `OIDC_CLI_CLIENT_ID=gfct-cli`, `PUBLIC_URL=https://git.acme.test`
- **WHEN** la CLI appelle `GET https://git.acme.test/.well-known/oauth-protected-resource`
- **THEN** la réponse contient `resource` = `https://git.acme.test`, `authorization_servers` = `["https://clerk.acme.test"]` et `gitfacet_cli_client_id` = `gfct-cli`

#### Scenario: pas de découverte en dev
- **GIVEN** `IDENTITY_PROVIDER=dev`
- **WHEN** on appelle `GET /.well-known/oauth-protected-resource`
- **THEN** la réponse est HTTP 404

### Requirement: Jeton non révocable
Un jeton accepté SHALL rester accepté jusqu'à son expiration (au plus `OIDC_MAX_LIFETIME_SECS`, 24 h par défaut), même si la personne quitte l'organisation entre-temps, puisque la passerelle ne garde aucun état. Les droits, eux, sont recalculés à chaque opération Git. Le renouvellement est fait par la CLI (capacité `cli`).

#### Scenario: départ pendant la validité du jeton
- **GIVEN** le compte de julien est suspendu chez l'émetteur à 10 h 00, alors que son jeton expire à 10 h 40
- **WHEN** julien lance `git pull` à 10 h 20, puis à 10 h 42
- **THEN** la première opération est acceptée avec ses droits actuels ; la seconde reçoit HTTP 401 et la CLI ne peut plus renouveler le jeton
