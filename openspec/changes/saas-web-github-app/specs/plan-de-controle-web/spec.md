## Purpose

Définir le plan de contrôle `web/` du SaaS GitFacet : rattachement des dépôts GitHub aux organisations Clerk par la GitHub App `GitFacet`, et délivrance à la passerelle d'un jeton limité à un dépôt. Termes : une **organisation Clerk** est l'espace de travail d'une entreprise ; une **installation** est la GitHub App installée sur un compte GitHub ; un **jeton d'installation** est un jeton GitHub de courte durée émis au nom de l'application.

## ADDED Requirements

### Requirement: Interface interne de jeton
`POST /api/internal/repo-token` SHALL n'accepter que `Authorization: Bearer <INTERNAL_API_SECRET>` (ou `<INTERNAL_API_SECRET_PREVIOUS>`), comparé par empreintes SHA-256 en temps constant. Un secret de moins de 32 caractères MUST désactiver la route (401). Le corps MUST être du JSON (`Content-Type: application/json`) de 4 Kio au plus. La réponse 200 MUST contenir exactement `workspace_id`, `workspace_slug`, `repo`, `branch`, `token`, `expires_at`. Toutes les réponses MUST porter `Cache-Control: no-store`.

#### Scenario: accès accordé
- **GIVEN** `user_alice` est membre de l'organisation Clerk qui a rattaché `acme/docs`, dépôt activé d'une installation active
- **WHEN** la passerelle demande `{"user_id":"user_alice","repo":"acme/docs"}`
- **THEN** la réponse est 200 avec les six champs et un jeton limité à `acme/docs`

#### Scenario: refus indiscernables
- **WHEN** le dépôt est inconnu, désactivé, d'une installation suspendue, ou l'utilisateur n'est pas membre
- **THEN** la réponse est `403 {"error":"forbidden"}` dans les quatre cas
- **AND** Clerk et Postgres sont appelés le même nombre de fois dans les quatre cas

#### Scenario: dépendance en panne
- **WHEN** Clerk, Postgres ou GitHub ne répond pas
- **THEN** la réponse est `503 {"error":"unavailable"}`

### Requirement: Jetons d'installation limités à un dépôt
Le jeton remis à la passerelle SHALL être demandé avec exactement `{"repositories":["<nom>"],"permissions":{"contents":"write","metadata":"read"}}`. Il MUST rester en mémoire vive seulement, 50 minutes au plus et jamais à moins de 10 minutes de son échéance ; `refresh: true` MUST forcer un jeton neuf.

#### Scenario: demandes simultanées
- **WHEN** deux demandes pour le même dépôt arrivent en même temps
- **THEN** GitHub ne reçoit qu'une demande de jeton

### Requirement: Rattachement d'une installation
Le retour d'installation SHALL vérifier le `state` signé (signature, échéance, cookie, utilisateur), revérifier le rôle `org:admin` dans Clerk, prouver que l'installation figure parmi celles de l'utilisateur sur GitHub et qu'il administre le compte GitHub, avant toute écriture. Une installation déjà rattachée à une autre organisation MUST être refusée. Un webhook MUST NOT rattacher une installation.

#### Scenario: identifiant d'installation d'autrui
- **WHEN** l'`installation_id` reçu ne figure pas dans la liste de l'utilisateur
- **THEN** il est renvoyé vers `/?github_error=not_admin` et rien n'est écrit

### Requirement: Webhook signé
`POST /api/github/webhook` SHALL vérifier `X-Hub-Signature-256` (HMAC-SHA256 du corps brut, temps constant) avant toute lecture du contenu, et MUST traiter une livraison `X-GitHub-Delivery` une seule fois.

#### Scenario: corps modifié
- **WHEN** un octet du corps est modifié après signature
- **THEN** la réponse est 401 et rien n'est traité

### Requirement: Interface par organisation
Le tableau de bord SHALL ne montrer que les installations et dépôts de l'organisation Clerk active. Seul `org:admin` MUST pouvoir modifier, et toute modification MUST venir de l'origine `APP_URL`. La page d'un dépôt exposé SHALL afficher `gfct auth login --url <passerelle>/<owner>/<repo>.git` et `git clone <passerelle>/<owner>/<repo>.git`.

#### Scenario: administrateur d'une autre organisation
- **WHEN** l'administrateur de l'organisation B tente de modifier un dépôt de l'organisation A
- **THEN** la réponse est 404 et rien n'est modifié

### Requirement: Santé et image
`GET /api/health` SHALL répondre `200 {"ok":true}` si Postgres répond à `SELECT 1`, 503 sinon. L'image de production MUST s'exécuter sous un utilisateur non-root et appliquer les migrations au démarrage sauf `GITFACET_MIGRATE_ON_START=0`.

#### Scenario: Postgres arrêté
- **WHEN** Postgres ne répond plus
- **THEN** `/api/health` répond 503
