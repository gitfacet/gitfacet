# cli — spécification

> **Spécification canonique** (source de vérité). Nouvelle capacité, écrite le 9 décembre 2026 d'après le code de `cli/` (binaire `gfct`) et [`cli/README.md`](../../../cli/README.md). Elle remplace la « page de connexion web » prévue dans la proposition `mvp-phase-1`. Décision : [ADR-005](../../../docs/adr/ADR-005-authentification-duale.md). État d'implémentation : `gfct auth login` et `gfct auth git-credential` en place ; `logout` et `whoami` sont des cibles, pas encore écrites. Retirée par rapport à la proposition : la « connexion en mode dev » ; en `dev`, l'identité est le nom d'utilisateur HTTP Basic, mis directement dans l'adresse (`http://bob:bob@localhost:8080/…`), sans la CLI.

## Purpose

Permettre à une personne de se connecter une fois à une passerelle GitFacet, puis d'utiliser `git` normalement (`clone`, `fetch`, `push`) sans jamais copier de jeton à la main, à la manière de `gh auth login`. La CLI obtient un jeton d'identité auprès de l'émetteur OIDC de l'entreprise, le garde sur le poste et le fournit à `git` quand il en a besoin.

Termes : **`gfct`** est le binaire de la CLI. La **passerelle** est le serveur git-acl. L'**émetteur** est le fournisseur d'identité de l'entreprise (Clerk, Google…). La **découverte RFC 9728** est le document public `/.well-known/oauth-protected-resource` de la passerelle, qui indique l'émetteur et le client OAuth à utiliser (capacité `identite`). **PKCE** (« S256 ») est un mécanisme standard qui empêche un tiers d'utiliser un code de connexion intercepté ; **`state`** et **`nonce`** sont deux valeurs aléatoires qui lient la réponse de l'émetteur à la demande de la CLI. La **boucle locale** est l'adresse `127.0.0.1` du poste lui-même. Un **assistant d'identifiants** (« credential helper ») est un programme que `git` appelle pour obtenir (`get`) ou oublier (`erase`) un mot de passe. L'**origine** d'une adresse est le trio protocole, hôte et port (`https://git.acme.test`).

## Requirements

### Requirement: Connexion par découverte
`gfct auth login --url <passerelle>` SHALL lire `GET <passerelle>/.well-known/oauth-protected-resource` et y prendre l'émetteur (`authorization_servers[0]`), le client OAuth de la CLI (`gitfacet_cli_client_id`) et, s'il existe, son secret public (`gitfacet_cli_client_secret`). Si la passerelle n'annonce rien (par exemple en `dev`, où l'adresse répond 404), la CLI MUST s'arrêter avec un message qui propose `--issuer` et `--client-id` ; ces options, si elles sont données toutes les deux, remplacent la découverte. L'émetteur MUST être en https. La CLI SHALL ensuite lire `<émetteur>/.well-known/openid-configuration` pour connaître les adresses de connexion et d'échange de jeton.

#### Scenario: connexion sans option
- **GIVEN** la passerelle `https://git.acme.test` annonce `authorization_servers = ["https://clerk.acme.test"]` et `gitfacet_cli_client_id = "gfct-cli"`
- **WHEN** alice lance `gfct auth login --url https://git.acme.test`
- **THEN** la CLI ouvre la page de connexion de `https://clerk.acme.test` pour le client `gfct-cli`

#### Scenario: passerelle sans découverte
- **GIVEN** une passerelle en `IDENTITY_PROVIDER=dev`
- **WHEN** on lance `gfct auth login --url http://localhost:8080`
- **THEN** la CLI s'arrête avec un code non nul et un message qui cite `--issuer` et `--client-id`

### Requirement: Adresse de la passerelle
`--url` SHALL accepter une origine (`https://git.acme.test`), un hôte seul (https implicite) ou l'adresse d'un dépôt (le chemin est ignoré). Le protocole `http` MUST être refusé sauf sur la boucle locale (`localhost`, `127.0.0.1`, `[::1]`, `*.localhost`).

#### Scenario: http refusé hors boucle locale
- **WHEN** on lance `gfct auth login --url http://git.acme.test`
- **THEN** la CLI s'arrête avec un code non nul, sans rien enregistrer

### Requirement: Connexion par code d'autorisation, PKCE, state et nonce
La CLI SHALL ouvrir dans le navigateur (`$BROWSER` s'il est défini ; `--no-browser` pour seulement afficher l'adresse) une demande de connexion avec un défi PKCE S256, un `state` et un `nonce` aléatoires, et un retour sur `http://127.0.0.1:<port>/callback` (`--callback-port`, port aléatoire par défaut). Un retour dont le `state` diffère MUST être refusé. Après l'échange du code, la CLI MUST vérifier que le jeton d'identité porte le même `nonce` et que son destinataire (`aud`) contient le client de la CLI ; les autres contrôles du jeton restent à la passerelle. Scopes : `openid email profile offline_access` ; avec Google, `openid email` et `access_type=offline`.

#### Scenario: retour falsifié
- **GIVEN** une connexion en attente sur la boucle locale
- **WHEN** une requête arrive sur `/callback` avec un `state` différent
- **THEN** la CLI ne l'utilise pas pour obtenir de jeton

### Requirement: Enregistrement local par origine
La CLI SHALL enregistrer, pour l'origine exacte de la passerelle, le jeton d'identité, le jeton de renouvellement s'il existe, l'émetteur, le client et l'adresse d'échange de jeton, dans `~/.config/gitfacet/hosts.json` (`$GF_CONFIG_DIR` ou `$XDG_CONFIG_HOME` pour changer de dossier). Ce fichier MUST être créé avec les droits 0600 (lisible par son seul propriétaire). Le jeton MUST NOT être écrit dans la configuration de `git`.

#### Scenario: deux passerelles
- **GIVEN** alice s'est connectée à `https://git.acme.test` puis à `https://git.autre.test`
- **WHEN** `git` demande un mot de passe pour `https://git.autre.test`
- **THEN** il reçoit le jeton de `git.autre.test`, jamais celui de `git.acme.test`

### Requirement: Configuration de git pour la seule passerelle
Sauf `--skip-git-config`, la CLI SHALL ajouter dans la configuration globale de `git`, pour la seule origine de la passerelle, une ligne `helper =` vide (qui écarte les assistants hérités, comme le trousseau du système) suivie de `helper = !'<chemin de gfct>' auth git-credential`.

#### Scenario: clone après connexion
- **GIVEN** alice a lancé `gfct auth login --url https://git.acme.test`
- **WHEN** elle lance `git clone https://git.acme.test/acme/company-brain.git`
- **THEN** `git` obtient le jeton par `gfct` sans rien lui demander, et le clone réussit avec ses droits

### Requirement: Assistant d'identifiants
`gfct auth git-credential get` SHALL rendre le jeton d'identité seulement si le protocole, l'hôte et le port demandés par `git` sont exactement ceux d'une passerelle enregistrée. Si le jeton expire dans moins de 2 minutes, la CLI SHALL le renouveler avec le jeton de renouvellement ; sans jeton de renouvellement valide, elle MUST ne rien rendre et inviter à relancer `gfct auth login`. `erase` SHALL effacer le jeton d'identité seulement s'il est celui que `git` signale comme refusé ; `git` ne l'appelle qu'après un 401, jamais après un 503 (capacité `identite`).

#### Scenario: renouvellement transparent
- **GIVEN** le jeton d'alice expire dans 1 minute et un jeton de renouvellement est enregistré
- **WHEN** elle lance `git fetch`
- **THEN** la CLI obtient un nouveau jeton, l'enregistre et le rend à `git`

#### Scenario: passerelle indisponible
- **GIVEN** la passerelle répond 503 parce que l'émetteur est injoignable
- **WHEN** alice lance `git fetch`
- **THEN** `git` échoue sans appeler `erase` et le jeton reste enregistré

### Requirement: Déconnexion et identité courante (cible)
La CLI SHALL offrir à terme `gfct auth logout --url <passerelle>` (efface les jetons enregistrés et la configuration de `git` pour cette origine) et `gfct auth whoami` (affiche, pour chaque passerelle enregistrée, l'email du jeton et sa date d'expiration). Ces commandes ne sont pas encore écrites.

#### Scenario: déconnexion (cible)
- **GIVEN** alice est connectée à `https://git.acme.test`
- **WHEN** elle lance `gfct auth logout --url https://git.acme.test`
- **THEN** `hosts.json` ne contient plus cette origine et `git` ne la configure plus

### Requirement: Client OAuth déclaré chez l'émetteur
Le client de la CLI SHALL être un client public (sans secret confidentiel), avec PKCE, une adresse de retour sur la boucle locale `http://127.0.0.1/callback` quel que soit le port, et le renouvellement autorisé. Son identifiant MUST figurer dans `OIDC_AUDIENCES` de la passerelle. Avec Google, c'est un client « application de bureau », dont le secret, non confidentiel, est publié par `OIDC_CLI_CLIENT_SECRET` ou passé par `--client-secret`.

#### Scenario: client absent de OIDC_AUDIENCES
- **GIVEN** `OIDC_AUDIENCES` ne contient pas l'identifiant du client de la CLI
- **WHEN** alice se connecte puis lance `git fetch`
- **THEN** la passerelle refuse le jeton avec HTTP 401
