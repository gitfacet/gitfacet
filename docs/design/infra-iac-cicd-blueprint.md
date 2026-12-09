# Plan directeur — infrastructure déclarative, DNS, Railway et chaînes de livraison GitFacet

Vague 1 : conception et spécification seulement. Rien dans ce document n'est encore appliqué.
Le cahier des charges d'exécution de la vague 2 est dans
[`opus-infra-package.md`](opus-infra-package.md) ; le manifeste de l'App GitHub est dans
[`infra/github-app/manifest.json`](../../infra/github-app/manifest.json).

Vocabulaire utilisé partout :

- **OpenTofu** (`tofu`) : outil qui lit des fichiers décrivant l'infrastructure voulue et la crée
  ou la corrige. Un **fournisseur** (« provider ») est le greffon qui parle à un service donné
  (Railway, Clerk…). L'**état** (« state ») est le fichier où OpenTofu note ce qu'il a créé.
- **Racine** : un dossier `infra/envs/<nom>/` qu'on applique d'un bloc, avec son propre état.
- **Empreinte** (« digest ») : l'identifiant `sha256:…` d'une image Docker, qui ne change jamais
  pour un contenu donné, contrairement à une étiquette comme `latest`.
- **Passerelle** : le serveur `git-acl-gateway` ; **web** : l'application Next.js de `web/`.

## 1. Résumé

Six sujets, dans l'ordre où la vague 2 les livre.

1. **État OpenTofu** dans une base Postgres Railway (`gitfacet-tfstate`), créée par un script
   idempotent ; aucun nouveau secret : l'adresse de la base se déduit de `RAILWAY_API_TOKEN`.
2. **Migration de la démo open source** de `gitfacet-demo` vers `gitfacet-oss-demo`, décrite par
   `infra/envs/oss-demo/`.
3. **Test de bout en bout sur le vrai GitHub** (`cd-e2e-live`), exécuté entre l'assemblage de
   l'image et son déploiement ; le déploiement n'a lieu que s'il réussit.
4. **SaaS** `gitfacet-saas` (environnements `staging` et `production`), décrit par
   `infra/envs/staging/` et `infra/envs/prod/` et quatre modules.
5. **Chaînes** `infra-ci.yml` (contrôles sur chaque demande de fusion) et `cd-saas.yml`
   (construction, préproduction, tests, promotion en production avec validation humaine).
6. **App GitHub** publique `GitFacet`, créée depuis un manifeste.

### Choix structurants

| # | Choix | Raison |
|---|---|---|
| C1 | Deux fournisseurs Railway dans le même module : `lachieh/railway` pour projets, environnements, services, base et volume ; `terraform-community-providers/railway` pour les seuls domaines personnalisés. | Le premier range chaque ressource dans **un** environnement (indispensable pour avoir une empreinte d'image différente en préproduction et en production) mais ne rend pas les enregistrements DNS d'un domaine. Le second les rend, mais applique les réglages d'un service à **tous** les environnements (`environmentId: null` dans son code). |
| C2 | DNS GoDaddy géré par `Mastercard/restapi` branché sur l'API v3. | Aucun fournisseur GoDaddy ne parle l'API v3 avec un jeton `Bearer` ; `CruGlobal/godaddy` utilise l'API v1 et le couple clé/secret. |
| C3 | Le client OAuth de la CLI est créé par `clerk_oauth_application`, puis complété par un script (`pkce_required`). | Le fournisseur Clerk n'envoie ni `redirect_uris` ni `pkce_required`. |
| C4 | Les identifiants Railway ne sont plus des secrets GitHub : ils sont retrouvés par nom à chaque exécution avec `RAILWAY_API_TOKEN`. | Supprime `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` et toute dérive entre secrets et réalité. |
| C5 | Déployer le SaaS = `tofu apply` avec les empreintes d'images en variables. | Le fournisseur attend la fin du déploiement et échoue s'il échoue ; revenir en arrière = réappliquer les empreintes précédentes. |
| C6 | Les images privées sont poussées par `docker push`, pas par `docker/build-push-action` avec `push: true`. | `tests/ci/verify-dist-and-workflows.sh` exige `push: false` sur cette action dans tous les workflows. |
| C7 | `default_events` du manifeste est vide. | `installation` et `installation_repositories` ne sont pas des abonnements : GitHub les envoie d'office et **refuse** un manifeste qui les liste. |

### Décisions qui reviennent à Antoine

| # | Décision | Bloque | Recommandation |
|---|---|---|---|
| D1 | `gitfacet.com` sans sous-domaine ne peut pas pointer vers Railway avec le DNS GoDaddy (voir §2.3). | Production web seulement. | Confier la zone DNS à Cloudflare (gratuit), ou prendre `www.gitfacet.com` comme adresse du site. |
| D2 | Le dépôt `eltonio450/git-acl` est privé sur un compte personnel : la validation humaine d'un environnement et les règles de branche exigent GitHub Pro. | Barrière de production. | Vérifier l'offre du compte ; à défaut, promotion par lancement manuel (§7.2). |
| D3 | Créer deux jetons : `GHCR_PULL_TOKEN` et `INFRA_GITHUB_TOKEN` (§3.4). | SaaS (pas la démo). | — |
| D4 | Créer l'instance Clerk de production et fournir ses clés et ses enregistrements DNS (§6.5). | Production seulement. | — |
| D5 | Dépôt servi par la démo et jeton associé (§4.2). | Migration de la démo. | Reprendre les valeurs de l'ancien service. |

## 2. Ce que les fournisseurs savent réellement faire

Tout ce qui suit a été lu dans les schémas réels (`terraform providers schema -json` après
téléchargement des fournisseurs), dans le code source des fournisseurs, dans la description
officielle de l'API GoDaddy v3 et par interrogation du schéma public de l'API Railway. Un
squelette des quatre modules et de la racine `staging` a été validé avec OpenTofu 1.13.11
(`tofu validate` : configuration valide).

Versions retenues, toutes présentes dans le registre OpenTofu :

| Fournisseur | Version | Remarque |
|---|---|---|
| `lachieh/railway` | `0.1.0` (exacte) | Publié le 31 octobre 2026, une seule version : à épingler strictement. |
| `terraform-community-providers/railway` | `~> 0.6.3` | Nom local `railwayc`. |
| `buildwithdeck/clerk` | `~> 0.7.3` | |
| `Mastercard/restapi` | `~> 3.0.0` | Alias `godaddy`. |
| `integrations/github` | `~> 6.13` | |
| `hashicorp/random` | `~> 3.9` | |

OpenTofu : `>= 1.11` obligatoire (variables secrètes jamais écrites dans l'état) ; la chaîne
utilise `1.13.11`. `terraform` 1.9.8, installé en local, ne suffit pas.

### 2.1 Clerk (`buildwithdeck/clerk`)

Avec la seule clé d'instance (`CLERK_API_KEY`, à laquelle on donne la valeur de
`CLERK_SECRET_KEY`), sans clé de plateforme :

| Besoin | Ressource | Couvert |
|---|---|---|
| Organisations activées | `clerk_application_settings` (`enable_organizations`, unique par instance) | Oui |
| Client OAuth de la CLI | `clerk_oauth_application` : `name`, `callback_url` (une seule adresse), `scopes` (texte, séparé par des espaces), `public`, `consent_screen_enabled` ; rend `client_id`, `discovery_url` | Partiel |
| Modèle de jeton Git | `clerk_jwt_template` : `name`, `claims` (JSON), `lifetime` | Oui |
| Organisations, comptes et adhésions de test | `clerk_organization`, `clerk_user`, `clerk_organization_membership` | Oui |
| Adresses de retour autorisées | `clerk_redirect_url` | Oui |
| Création d'application, domaine de production, configuration d'instance | `clerk_application`, `clerk_domain`, `clerk_instance_config` | **Non** : exigent la clé de plateforme (`CLERK_PLATFORM_API_KEY`, bêta) |

Limite du client OAuth : le fournisseur envoie `callback_url` (champ marqué obsolète par
Clerk), `scopes`, `public`, `consent_screen_enabled`, et rien d'autre. L'API Clerk, elle,
accepte `redirect_uris` (liste), `pkce_required` et `public` à la création comme à la
modification (`PATCH /v1/oauth_applications/{id}`). Clerk documente le client de CLI avec
`redirect_uris: ["http://127.0.0.1/callback"]` (sans port : le port réel n'apparaît que dans
la demande d'autorisation), `public: true`, `pkce_required: true`.

Extension retenue : `clerk_oauth_application` crée le client avec
`callback_url = "http://127.0.0.1/callback"` et `public = true`, puis
`infra/scripts/clerk-oauth-app-ensure.sh` envoie
`{"pkce_required": true, "redirect_uris": ["http://127.0.0.1/callback"]}`, relit l'objet et
échoue si l'un des deux champs diffère. `public` ne peut plus changer après création.

### 2.2 Railway

`RAILWAY_API_TOKEN` est un jeton d'espace de travail, envoyé en `Authorization: Bearer` ; les
deux fournisseurs l'acceptent tel quel.

`lachieh/railway` (ressources rangées par environnement) :

| Besoin | Ressource et attributs |
|---|---|
| Projet | `railway_project` : `name`, `workspace_id`, `default_environment_name` ; rend `default_environment_id` |
| Environnement | `railway_environment` : `project_id`, `name` |
| Service depuis une image privée | `railway_service` : `source.image.image` (étiquette ou empreinte), `deploy.registry_credentials { username, password }` |
| Service alimenté par `railway up` | `railway_service` : `source.empty {}` |
| Santé, redémarrage, commande avant déploiement | `deploy.healthcheck_path`, `healthcheck_timeout`, `restart_policy_type`, `restart_policy_max_retries`, `pre_deploy_command` (liste) |
| Variables | `variables` (visibles), `secret_variables` + `secret_variables_version` (envoyées, jamais écrites dans le plan ni l'état), `preserve_variables` (posées à la main, conservées), `variable_references` (valeur d'une autre ressource, ex. `DATABASE_URL`) |
| Postgres géré | `railway_database` : `engine = "postgres"` ; crée son volume `<nom>-volume` |
| Volume | `railway_volume` : `name`, `size_mb` ; monté par `volume_mounts = { "/cache/josh" = <nom> }` |
| Attendre le déploiement | `wait_for_deployment { timeout }` : l'application échoue si le déploiement échoue |
| Identifiant Railway du service | attribut `railway_id` |

Trois comportements à connaître :

- La configuration d'un service est sa définition entière : un réglage non écrit revient à la
  valeur par défaut de Railway, une variable non listée est supprimée. Les domaines non listés,
  eux, restent attachés.
- Railway n'empêche pas deux applications simultanées sur le même environnement : une seule à
  la fois (verrou de l'état + groupe de concurrence des workflows).
- Le quota d'appels est par espace de travail (1 000 par heure en offre Hobby, 10 000 en Pro) ;
  un plan coûte environ 5 appels par environnement et 2 par ressource.

Domaines personnalisés : `lachieh/railway` n'accepte que `custom_domains = { "<hôte>" = { port } }`
et ne rend aucun enregistrement DNS. `terraform-community-providers/railway` rend, pour
`railway_custom_domain` : `host_label`, `zone`, `dns_record_value` (cible du CNAME),
`verification_host_label` et `verification_record_value` (enregistrement TXT de preuve de
propriété). Il lit `status.dnsRecords[0]`, `verificationDnsHost` et `verificationToken` de l'API
Railway ; il ne rend pas le type d'enregistrement demandé (`recordType`).

Railway exige les deux enregistrements : sans le TXT, le domaine répond 404 même si le CNAME
est en place.

### 2.3 GoDaddy, API v3

Base : `https://api.godaddy.com/v3/domains`, en-tête `Authorization: Bearer <jeton>`.

| Opération | Appel | Réponse |
|---|---|---|
| Lister | `GET /zones/{zone}/dns-records?type=&name=&page=&pageSize=` (100 au plus par page) | `{ "items": [...], "links": [...] }` |
| Créer | `POST /zones/{zone}/dns-records` | `201`, l'enregistrement avec son `recordId` |
| Remplacer | `PUT /zones/{zone}/dns-records/{recordId}` (tous les champs) | `200` |
| Supprimer | `DELETE /zones/{zone}/dns-records/{recordId}` | `204` |

Un enregistrement : `name` (relatif à la zone, `@` pour la racine), `type`, `data` (la valeur),
`ttl` (durée de mise en cache, de 600 à 86 400 secondes), tous obligatoires ; `recordId` est
attribué par GoDaddy. Types admis : `A`, `AAAA`, `CNAME`, `MX`, `TXT`, `NS`, `SRV`, `SOA`, `CAA`.
Les écritures sont immédiates.

Quatre conséquences :

- **Pas de lecture d'un enregistrement par son identifiant.** `restapi_object` lit donc la
  liste filtrée et y cherche le `recordId` (`read_search`).
- **Pas de CNAME à la racine** (dit explicitement par la description du type), et aucun type
  `ALIAS`. Railway demande un CNAME ; sa documentation range GoDaddy parmi les hébergeurs DNS
  incompatibles avec un domaine racine et recommande de confier la zone à Cloudflare. C'est la
  décision D1. Les sous-domaines (`git`, `staging`, `git-staging`, `demo`) ne sont pas concernés.
- **Durée de cache minimale de 600 s** : une correction DNS met jusqu'à 10 minutes à se voir.
- **Un enregistrement déjà présent** (page d'attente GoDaddy sur `@` ou `www`) fait échouer la
  création : `infra/scripts/godaddy-dns-audit.sh` les liste avant la première application.

### 2.4 GitHub (`integrations/github`)

| Besoin | Ressource |
|---|---|
| Environnement Actions et validation humaine | `github_repository_environment` : `environment`, `reviewers { users }` (identifiants numériques, 6 au plus), `prevent_self_review`, `can_admins_bypass`, `deployment_branch_policy` |
| Branches autorisées à déployer | `github_repository_environment_deployment_policy` : `branch_pattern` |
| Variables et secrets d'environnement | `github_actions_environment_variable`, `github_actions_environment_secret` (`value`) |
| Règles sur `main` | `github_repository_ruleset` (`deletion`, `non_fast_forward`, `pull_request`, `required_status_checks`) |

Le jeton automatique d'un workflow ne peut gérer ni environnements ni règles : il faut un jeton
dédié (`INFRA_GITHUB_TOKEN`, §3.4).

## 3. Architecture de `infra/`

### 3.1 Arborescence

```text
infra/
  README.md
  versions.tofu.env                 # version d'OpenTofu et de Trivy lues par les workflows
  bootstrap/
    create-tfstate-db.sh            # base d'état : crée si absente, rend PG_CONN_STR
  modules/
    clerk/    {main,variables,outputs,versions}.tf
    railway/  {main,variables,outputs,versions}.tf
    dns/      {main,variables,outputs,versions}.tf
    github/   {main,variables,outputs,versions}.tf
  envs/
    oss-demo/ {backend,providers,main,variables,outputs}.tf + .terraform.lock.hcl
    staging/  (idem)
    prod/     (idem)
  scripts/
    railway-gql.sh                  # un appel à l'API Railway, erreurs traitées
    railway-ids.sh                  # projet/environnement/service → identifiants, par nom
    railway-domain-status.sh        # état de vérification et de certificat d'un domaine
    clerk-oauth-app-ensure.sh       # complète le client OAuth (PKCE, adresse de retour)
    clerk-mint-git-token.sh         # jeton Git d'un compte de test (tests SaaS)
    godaddy-dns-audit.sh            # liste la zone et signale les conflits (lecture seule)
    migrate.sh                      # migrations SQL, embarqué dans l'image web
    tofu-env.sh                     # prépare l'environnement d'un `tofu` (PG_CONN_STR, TF_VAR_*)
  docker/
    web.Dockerfile                  # image privée du site
  github-app/
    manifest.json
    create-app.sh                   # création de l'App en une action
  tests/
    mock-apis.py                    # faux Railway, GoDaddy et Clerk pour l'essai à blanc
    dns-fixture/main.tf             # racine minimale qui applique le module dns sur le faux GoDaddy
    dry-run.sh
```

### 3.2 État distant

Base Postgres du projet Railway `gitfacet-tfstate`, dans l'espace de travail `Git Facet`
(`0bd3c23c-5f19-401e-9671-801c378e8e30`). Une seule base, `tfstate`, trois schémas :

| Racine | Schéma | Contient |
|---|---|---|
| `infra/envs/oss-demo` | `oss_demo` | Projet `gitfacet-oss-demo`, client OAuth de la démo, DNS `demo`, règles du dépôt |
| `infra/envs/staging` | `staging` | Projet `gitfacet-saas`, environnement `staging`, Clerk de test, DNS de préproduction |
| `infra/envs/prod` | `prod` | Environnement `production`, DNS de production |

Chaque racine déclare seulement le schéma ; l'adresse vient de la variable d'environnement
`PG_CONN_STR`, jamais d'un fichier :

```hcl
terraform {
  required_version = ">= 1.11"
  backend "pg" {
    schema_name = "staging"
  }
}
```

Le verrou est un verrou consultatif Postgres : il tombe seul si la connexion se coupe, il n'y a
donc pas de déverrouillage forcé à prévoir. OpenTofu crée schéma, table et index au premier
`tofu init`.

L'état n'est pas chiffré par OpenTofu, volontairement : les secrets qu'il contient (jeton de
tirage d'images, secret partagé) sont aussi lisibles dans les variables Railway par quiconque a
accès à l'espace de travail, et c'est ce même accès qui donne l'adresse de la base. Le
chiffrement ajouterait un secret à gérer sans réduire l'exposition. À activer si la base d'état
quitte un jour cet espace de travail.

### 3.3 `infra/bootstrap/create-tfstate-db.sh`

Entrées (variables d'environnement) : `RAILWAY_API_TOKEN` (obligatoire), `RAILWAY_WORKSPACE_ID`
(défaut : l'identifiant ci-dessus), `TFSTATE_PROJECT_NAME` (défaut `gitfacet-tfstate`),
`RAILWAY_GRAPHQL_ENDPOINT` (défaut `https://backboard.railway.com/graphql/v2`, redéfinie par
l'essai à blanc).

Deux modes : `ensure` (défaut ; crée ce qui manque) et `--print-only` (ne crée rien, échoue si
la base n'existe pas ; utilisé par les plans sur demande de fusion).

Étapes, chacune « chercher, sinon créer » :

1. `projects(workspaceId:)` : chercher le projet par nom ; sinon
   `projectCreate(input: { name, workspaceId, defaultEnvironmentName: "production", isPublic: false })`.
2. Service `postgres` : sinon `serviceCreate` avec l'image
   `ghcr.io/railwayapp-templates/postgres-ssl:17` et les variables `POSTGRES_USER=tfstate`,
   `POSTGRES_DB=tfstate`, `POSTGRES_PASSWORD=<openssl rand -hex 24>`,
   `PGDATA=/var/lib/postgresql/data/pgdata`.
3. Volume : sinon `volumeCreate(input: { projectId, environmentId, serviceId, mountPath: "/var/lib/postgresql/data" })`.
4. Accès réseau : `tcpProxies(environmentId, serviceId)` ; sinon
   `tcpProxyCreate(input: { environmentId, serviceId, applicationPort: 5432 })`.
5. Premier déploiement : `serviceInstanceDeployV2(environmentId, serviceId)` si le service n'a
   jamais été déployé, puis attente (5 minutes au plus) d'une réponse à `select 1`.
6. Lecture du mot de passe par `variables(projectId, environmentId, serviceId)` : il n'est
   généré qu'à la création et jamais stocké ailleurs.

Sortie : `PG_CONN_STR=postgres://tfstate:<mot de passe>@<domaine>:<port>/tfstate?sslmode=require`.
Sous GitHub Actions, le script masque d'abord le mot de passe (`::add-mask::`), écrit la ligne
dans `$GITHUB_ENV` et n'affiche rien ; ailleurs il n'affiche la ligne qu'avec `--print`.

Sauvegardes : la planification des sauvegardes du volume ne se règle pas par l'API des
fournisseurs ; elle s'active une fois à la main dans Railway (liste de contrôle §4.4).

### 3.4 Secrets et variables

Déjà en place sur `eltonio450/git-acl` : `CD_E2E_GITHUB_TOKEN`, `RAILWAY_API_TOKEN`,
`GODADDY_API_TOKEN`, `CLERK_SECRET_KEY`, `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`.

À créer par Antoine :

| Nom | Nature | Portée minimale | Sert à |
|---|---|---|---|
| `GHCR_PULL_TOKEN` (secret) et `GHCR_PULL_USERNAME` (variable) | Jeton personnel **classique** `read:packages` (le registre d'images de GitHub n'accepte pas les jetons à portée fine) | Lecture des paquets | Railway tire les images privées |
| `INFRA_GITHUB_TOKEN` (secret) | Jeton à portée fine sur `eltonio450/git-acl` | Administration, Environnements, Secrets, Variables : écriture | Fournisseur `github` |
| `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY`, `GITHUB_APP_WEBHOOK_SECRET`, `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | Secrets d'environnement (`staging`, `production`) | — | Écrits par `create-app.sh` (§8) |
| `CLERK_SECRET_KEY`, `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` de production | Secrets de l'environnement `production` | — | Remplacent ceux du dépôt en production |

À supprimer après la migration : `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID`.

Correspondance avec OpenTofu, faite par `infra/scripts/tofu-env.sh` :

| Entrée | Devient |
|---|---|
| `RAILWAY_API_TOKEN` | `TF_VAR_railway_token` (les deux fournisseurs Railway) et, par le script d'amorçage, `PG_CONN_STR` |
| `CLERK_SECRET_KEY` | `CLERK_API_KEY` (fournisseur) et `TF_VAR_clerk_secret_key` (variable du site) |
| `GODADDY_API_TOKEN` | `TF_VAR_godaddy_api_token` |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (fournisseur `github`) |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |

Le jeton Railway n'est jamais exporté sous le nom `RAILWAY_TOKEN` dans une étape qui lance la
CLI Railway : la CLI lit ce nom comme un jeton de projet.

## 4. Démo open source : `gitfacet-demo` → `gitfacet-oss-demo`

### 4.1 Ce que crée `infra/envs/oss-demo/`

| Ressource | Détail |
|---|---|
| `railway_project.this` | `gitfacet-oss-demo`, `workspace_id` de l'espace `Git Facet`, environnement par défaut `production`, `prevent_destroy` |
| `railway_service.gateway` | `source = { empty = {} }` : le code arrive par `railway up` depuis `dist/release/` |
| Réglages du service | Mêmes valeurs que `dist/railway/railway.toml` : constructeur `DOCKERFILE`, `Dockerfile`, santé `/ready` en 60 s, `ON_FAILURE`, 10 essais. Sans cette copie, chaque application remettrait les valeurs par défaut que le fichier `railway.toml` corrigerait au déploiement suivant. |
| `module.clerk` | Client OAuth public `gfct-oss-demo` (§5.1), sans modèle de jeton |
| `railway_custom_domain.gateway` | `demo.gitfacet.com`, port 8080 |
| `module.dns` | CNAME `demo` et TXT de preuve, tirés du domaine ci-dessus |
| `module.github` | Règle sur `main` : suppression et réécriture d'historique interdites (§5.4) |

Variables du service `gateway` :

| Variable | Valeur |
|---|---|
| `IDENTITY_PROVIDER` | `oidc` |
| `OIDC_ISSUER` | `https://glorious-leech-9328.clerk.accounts.dev` |
| `OIDC_CLI_CLIENT_ID` | `module.clerk.gfct_client_id` |
| `PUBLIC_URL` | `https://demo.gitfacet.com` |
| `PORT` | `8080` |
| `GITHUB_REPO` | variable `demo_github_repo` (décision D5) |
| `GITHUB_TOKEN` | **non géré** : listé dans `preserve_variables`, posé une fois à la main dans Railway |

`ORG_DOMAIN` et `OIDC_AUDIENCES` restent absents : c'est le « profil Clerk » déjà couvert par
`tests/ci/verify-dist-and-workflows.sh`.

Pas de volume : le cache de la démo reste éphémère, comme aujourd'hui.

### 4.2 Chaîne après migration

```text
ci (main) → cd-dist → cd-e2e-live → cd-railway (déploie, puis vérifie)
```

GitHub n'autorise pas plus de trois workflows enchaînés par `workflow_run` : la chaîne en
compte exactement trois après `ci`. La vérification après déploiement est donc une étape de
`cd-railway`, pas un quatrième workflow.

`cd-railway.yml` modifié :

- Déclencheur : `workflow_run` sur `cd-e2e-live` (au lieu de `cd-dist`), plus le lancement manuel.
- Récupère d'abord le dépôt, puis télécharge l'artefact `dist-release` que `cd-e2e-live` a
  republié sous le même nom (`run-id: ${{ github.event.workflow_run.id }}` reste donc inchangé).
- `infra/scripts/railway-ids.sh gitfacet-oss-demo production gateway` rend les trois identifiants.
- Déploie avec le jeton d'espace de travail :
  `RAILWAY_API_TOKEN=… railway up --ci --path-as-root --project <id> --environment <id> --service <id> --message <msg> dist/release`.
- Sans `RAILWAY_API_TOKEN` : annonce et succès sans déployer, comme aujourd'hui.
- Étape finale `tests/e2e/smoke-deployed.sh https://demo.gitfacet.com` : `/healthz` et `/ready`
  à 200, découverte `/.well-known/oauth-protected-resource` annonçant l'émetteur Clerk et le
  client OAuth attendus, `git ls-remote` sans identité refusé en 401.

### 4.3 Déroulé

1. `create-tfstate-db.sh`, puis `tofu apply` de `oss-demo` : le projet, le service vide, le
   client OAuth, le domaine et le DNS existent. L'ancienne démo n'est pas touchée.
2. Antoine pose `GITHUB_TOKEN` sur le nouveau service et confirme `demo_github_repo` (D5).
3. Fusion de la demande qui ajoute `cd-e2e-live.yml` et modifie `cd-railway.yml`. La première
   exécution sur `main` déploie la nouvelle démo et lance la vérification.
4. Recette par Antoine : `gfct auth login --url https://demo.gitfacet.com`, clone filtré, push
   autorisé, push refusé.
5. Retour arrière tant que l'étape 6 n'est pas faite : annuler la demande de fusion ; les
   anciens secrets et l'ancien projet sont intacts.

### 4.4 Liste de contrôle de suppression de `gitfacet-demo`

À faire par Antoine, une fois la recette passée et deux déploiements automatiques réussis :

1. Relever les variables de l'ancien service et vérifier qu'aucune ne manque au nouveau.
2. Vérifier qu'aucun client ne pointe encore sur l'ancienne adresse `*.up.railway.app`.
3. Supprimer les secrets GitHub `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID`.
4. Supprimer dans Clerk l'ancien client OAuth de la démo, s'il existe.
5. Révoquer le jeton de projet Railway de l'ancien projet.
6. Supprimer le projet `gitfacet-demo` de l'espace personnel.
7. Activer les sauvegardes du volume de `gitfacet-tfstate`.
8. Vérifier que `dist/railway/README.md` (section 4) décrit la nouvelle chaîne.

## 5. Test de bout en bout sur le vrai GitHub

### 5.1 Ce que le test prouve

L'image construite depuis le dossier distribuable, lancée telle qu'en production, branchée en
HTTPS sur `https://github.com/gitfacet/git-acl-cd-e2e.git`, filtre bien les lectures et
n'écrit dans GitHub que ce qui est permis. Les bancs existants utilisent un amont Git local :
celui-ci est le seul à traverser GitHub.

Identité : un faux fournisseur d'identité local en TLS, et le vrai binaire `gfct`.

### 5.2 `.github/workflows/cd-e2e-live.yml`

```yaml
name: cd-e2e-live
on:
  workflow_run:
    workflows: [cd-dist]
    types: [completed]
    branches: [main]
  workflow_dispatch:
permissions:
  actions: read
  contents: read
concurrency:
  group: cd-e2e-live-github
  cancel-in-progress: false
```

Un seul travail `live`, 30 minutes au plus, exécuté si le lancement est manuel ou si `cd-dist`
a réussi :

1. Récupérer le dépôt au commit testé (`github.event.workflow_run.head_sha`).
2. Télécharger `dist-release` de l'exécution `cd-dist` (lancement manuel : `./dist/assemble.sh`).
3. Installer Rust (`dtolnay/rust-toolchain`, version de `ci.yml`) et le cache (`cli`).
4. Construire l'image avec `docker/build-push-action` (`push: false`, `load: true`, étiquette
   `git-acl-release:live`, cache `scope=git-acl-dist`).
5. Lancer `bash tests/e2e/run-cd-live-github.sh` avec `CD_E2E_GITHUB_TOKEN`.
6. `if: always()` : `bash tests/e2e/run-cd-live-github.sh --reset-only`.
7. `if: always()` : publier les journaux (`tests/e2e/.work/cd-live/*.log`) en artefact.
8. En cas de succès : republier le dossier distribuable sous le nom `dist-release`.

Sans `CD_E2E_GITHUB_TOKEN`, le travail **échoue** : un test sauté laisserait passer le
déploiement.

Sérialisation, deux niveaux :

- Le groupe de concurrence, au nom fixe, interdit deux exécutions simultanées, quel que soit
  le déclencheur. Limite de GitHub à connaître : une seule exécution peut attendre dans un
  groupe ; une plus récente remplace celle qui attendait. Aucune exécution n'est interrompue
  en cours, mais ce n'est pas une file complète. Le dernier commit est toujours testé.
- Un verrou dans le dépôt de test lui-même, pour couvrir un lancement à la main depuis un
  poste : la référence `refs/locks/cd-e2e-live`, créée par un push qui échoue si elle existe.
  Elle porte l'identifiant de l'exécution et l'heure ; un verrou de plus de 45 minutes est
  repris par `--force-with-lease`. Elle est supprimée à la fin et par `--reset-only`.

### 5.3 `tests/e2e/run-cd-live-github.sh`

Entrées : `CD_E2E_GITHUB_TOKEN` (obligatoire), `GITACL_IMAGE` (défaut `git-acl-release:live`),
`CD_E2E_REPO` (défaut `gitfacet/git-acl-cd-e2e`), `KEEP=1` pour garder le conteneur.

Le jeton n'apparaît ni dans une adresse ni dans une ligne de commande : il passe à `git` par
`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_0=http.https://github.com/.extraheader`, et au conteneur par
`docker run -e GITHUB_TOKEN` (valeur lue dans l'environnement). Le script masque le jeton et sa
forme encodée en base 64 dans les journaux.

**Remise à zéro déterministe** (au début, et seule avec `--reset-only`) :

1. Construire l'arbre de départ en local, avec auteur, dates et message fixes : le commit
   obtenu a toujours le même identifiant, écrit dans `tests/e2e/live/SEED_SHA` et vérifié.
2. `git push --force` de ce commit sur `refs/heads/main`.
3. Supprimer toute autre branche ou étiquette du dépôt distant.
4. Relire `git ls-remote` : `main` doit valoir `SEED_SHA`, sinon échec.

Arbre de départ :

```text
.org/admins.yaml                 admins : etienne
.org/groups/dev.yaml             membres : alice
.permissions                     "@all": read
README.md
dev/.permissions                 "@dev": write
dev/notes.md
dev/a-supprimer.md
direction/.permissions           inherit: false ; etienne: admin
direction/strategie.md           contient MARQUEUR_DIRECTION_7f3a
rh/confidentiel/.permissions     inherit: false ; etienne: admin
rh/confidentiel/salaires.md      contient MARQUEUR_SALAIRES_42
```

Identités : `alice` (écrit dans `dev/`), `bob` (lecture seule), `etienne` (administrateur).

**Mise en place :**

- Faux fournisseur d'identité : `tests/e2e/oidc/mock-idp.py`, étendu (§5.5) ; émetteur
  `https://127.0.0.1:<port>`.
- Certificats : le conteneur et `gfct` doivent faire confiance à la fois à l'autorité du faux
  fournisseur et aux autorités publiques (GitHub). Le script fabrique deux fichiers de
  confiance, chacun = autorités d'origine + autorité de test : l'un depuis le fichier du
  conteneur (`/etc/ssl/certs/ca-certificates.crt`, extrait de l'image), l'autre depuis celui
  du poste. `SSL_CERT_FILE` pointe dessus ; le mettre sur la seule autorité de test couperait
  l'accès à GitHub.
- Conteneur : `docker run --network host` (le conteneur doit joindre le faux fournisseur sur
  la boucle locale), avec `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_CLI_CLIENT_ID=gfct-cd-e2e`,
  `GITHUB_REPO=https://github.com/gitfacet/git-acl-cd-e2e`, `GITHUB_TOKEN`, `PORT=18080`,
  `PUBLIC_URL=http://127.0.0.1:18080`, `SSL_CERT_FILE`. Attente de `/ready` à 200 (90 s).
- Connexion : `gfct auth login --url http://127.0.0.1:18080` pour chaque identité, avec un
  dossier de configuration séparé (`GF_CONFIG_DIR`) et `BROWSER=tests/e2e/live/fake-browser.sh`,
  qui suit la redirection avec `curl` à la place d'un navigateur.

**Scénarios** (chaque « GitHub inchangé » se vérifie par `git ls-remote` direct avec le jeton) :

| # | Action | Attendu |
|---|---|---|
| L1a | `alice` clone par la passerelle | `dev/` et `README.md` présents ; `direction/` et `rh/` absents de l'arbre, de `git log --all --name-only` et de `git rev-list --objects --all` |
| L1b | `alice` demande les objets cachés | `git cat-file -e` échoue pour l'identifiant de `strategie.md`, de `salaires.md` et des arbres `direction` et `rh` |
| L1c | `bob` clone | Même vue en lecture ; `etienne` voit tout |
| L2a | `alice` pousse un commit qui crée `direction/intrus.md` | Refus `git-acl: refusé`, GitHub inchangé |
| L2b | `bob` pousse une modification de `README.md` | Refus (pas de droit d'écriture), GitHub inchangé |
| L2c | `alice` pousse vers `refs/heads/autre` | Refus `branche`, aucune branche créée sur GitHub |
| L2d | `alice` pousse une modification de `dev/.permissions` | Refus (fichier de droits), GitHub inchangé |
| L2e | `alice` pousse la suppression de `main` et un push forcé | Refus, GitHub inchangé |
| L3 | `alice` pousse trois commits : création de `dev/cd-live.md`, modification de `dev/notes.md`, suppression de `dev/a-supprimer.md` | Accepté. Clone administrateur **direct** depuis GitHub : trois nouveaux commits au-dessus de `SEED_SHA`, auteur et message conservés, fichiers conformes ; `git rev-parse HEAD:direction`, `HEAD:rh`, `HEAD:.org` et `HEAD:.permissions` identiques à ceux de `SEED_SHA` |
| L4a | `alice` clone ; un commit administrateur modifie `README.md` directement sur GitHub ; `alice` pousse | Refus propre (branche en retard), le commit administrateur est toujours la tête de GitHub ; après `git pull --rebase`, le push passe et les deux commits sont dans l'historique |
| L4b | `alice` clone ; un commit administrateur modifie `direction/strategie.md` directement sur GitHub ; `alice` pousse | Accepté ou refusé proprement ; dans les deux cas le commit administrateur reste ancêtre de la tête de GitHub et `HEAD:direction` est celui du commit administrateur |
| L5 | `alice` et `bob` reclonent par la passerelle | Les commits de L3 et L4 sont visibles, les dossiers cachés toujours absents (mêmes contrôles que L1a et L1b) |
| L6 | Recherche des deux marqueurs dans tout ce que `alice` et `bob` ont reçu et dans la sortie de la passerelle vue par le client | Aucune occurrence |

Fin : résumé `cd-live : N/N scénarios OK`, code de sortie non nul au premier échec constaté,
puis arrêt du conteneur. La remise à zéro finale est faite par l'étape `if: always()`.

### 5.4 Règles sur `main` et `cd-dist`

`cd-dist` pousse directement sur `main` (`chore(dist): publish dist/release … [skip ci]`). Une
règle exigeant une demande de fusion ou des contrôles obligatoires casserait cette étape. La
règle posée par `module.github` se limite donc à interdire la suppression et la réécriture
d'historique de `main`. L'exigence de demande de fusion est une option (`require_pull_request`,
défaut `false`) à n'activer qu'après avoir donné au robot d'Actions un droit de contournement.

### 5.5 Deux modifications de code nécessaires

- **`gfct` ne fait confiance qu'aux autorités publiques embarquées** (`reqwest` avec la seule
  option `rustls-tls`) : il refusera le certificat du faux fournisseur, quelle que soit la
  valeur de `SSL_CERT_FILE`. La vague 2 ajoute l'option `rustls-tls-native-roots` dans
  `cli/Cargo.toml` (celle qu'utilise déjà la passerelle). C'est aussi utile aux utilisateurs
  derrière un mandataire d'entreprise.
- **Le faux fournisseur ne sait que renouveler un jeton.** Il faut lui ajouter `GET /authorize`
  (approbation immédiate : redirection vers `redirect_uri` avec `code` et `state` ; l'identité
  vient du paramètre `login_hint`, sinon de `MOCK_IDP_USER`) et l'échange `authorization_code`
  sur `/oauth/token`, avec contrôle du vérificateur PKCE (S256) et retour d'un jeton portant
  `nonce`, `aud`, `email`, `email_verified`. Le comportement actuel, utilisé par
  `run-oidc-e2e.sh`, ne change pas.

## 6. SaaS `gitfacet-saas`

### 6.1 Vue d'ensemble

```text
                 gitfacet.com / staging.gitfacet.com        git.gitfacet.com / git-staging.gitfacet.com
                              │                                              │
                         ┌────▼────┐   http://web.railway.internal:3000  ┌───▼─────┐
                         │   web   │◄────────────────────────────────────│ gateway │──► GitHub
                         └────┬────┘      Authorization: Bearer          └───┬─────┘
                              │           INTERNAL_API_SECRET                │
                         ┌────▼────┐                                   ┌─────▼──────┐
                         │postgres │                                   │ /cache/josh│
                         └─────────┘                                   └────────────┘
```

Un projet Railway, deux environnements. Le projet est créé par la racine `staging`
(`default_environment_name = "staging"`, `prevent_destroy`) ; la racine `prod` lit son
identifiant dans l'état de `staging` (`terraform_remote_state`, schéma `staging`) et crée
l'environnement `production`. `staging` s'applique donc toujours avant `prod`, ce qui est
l'ordre de la chaîne.

### 6.2 Module `infra/modules/railway`

Entrées :

| Variable | Type | Rôle |
|---|---|---|
| `environment_id` | texte | Environnement Railway cible |
| `gateway_image`, `web_image` | texte | `ghcr.io/eltonio450/gitfacet-gateway-saas@sha256:…`, `ghcr.io/eltonio450/gitfacet-web@sha256:…` |
| `ghcr_pull_username`, `ghcr_pull_token` | texte, secret | Tirage des images privées |
| `web_domain`, `gateway_domain` | texte | Domaines personnalisés |
| `gateway_variables`, `web_variables` | table | Variables visibles |
| `gateway_secret_variables`, `web_secret_variables` | table secrète | Variables jamais écrites dans l'état |
| `secrets_version` | texte | À changer pour renvoyer les secrets à Railway |
| `josh_pool_max_workers` | nombre (défaut 4) | Nombre de processus `josh-proxy` |
| `josh_cache_size_mb` | nombre (défaut 20 000) | Taille du volume |

Ressources :

```hcl
resource "random_password" "internal_api_secret" {
  length  = 64
  special = false
}

resource "railway_database" "postgres" {
  environment_id = var.environment_id
  name           = "postgres"
  engine         = "postgres"
}

resource "railway_volume" "josh_cache" {
  environment_id = var.environment_id
  name           = "josh-cache"
  size_mb        = var.josh_cache_size_mb
}

resource "railway_service" "web" {
  environment_id = var.environment_id
  name           = "web"
  source         = { image = { image = var.web_image } }
  deploy = {
    registry_credentials       = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path           = "/sign-in"
    healthcheck_timeout        = 120
    restart_policy_type        = "ON_FAILURE"
    restart_policy_max_retries = 10
    pre_deploy_command         = ["sh /app/migrate.sh"]
  }
  variables = merge(var.web_variables, { PORT = "3000", HOSTNAME = "::" })
  secret_variables = merge(var.web_secret_variables, {
    INTERNAL_API_SECRET = random_password.internal_api_secret.result
  })
  secret_variables_version = var.secrets_version
  variable_references = {
    DATABASE_URL = { resource = railway_database.postgres.address, output = "DATABASE_URL" }
  }
  wait_for_deployment = { timeout = "15m" }
}

resource "railway_service" "gateway" {
  environment_id = var.environment_id
  name           = "gateway"
  source         = { image = { image = var.gateway_image } }
  deploy = {
    registry_credentials       = { username = var.ghcr_pull_username, password = var.ghcr_pull_token }
    healthcheck_path           = "/ready"
    healthcheck_timeout        = 120
    restart_policy_type        = "ON_FAILURE"
    restart_policy_max_retries = 10
  }
  variables = merge(var.gateway_variables, {
    PORT                  = "8080"
    INTERNAL_API_URL      = "http://web.railway.internal:3000"
    JOSH_POOL_MAX_WORKERS = tostring(var.josh_pool_max_workers)
    JOSH_CACHE_DIR        = "/cache/josh"
    RAILWAY_RUN_UID       = "0"
  })
  secret_variables = merge(var.gateway_secret_variables, {
    INTERNAL_API_SECRET = random_password.internal_api_secret.result
  })
  secret_variables_version = var.secrets_version
  volume_mounts            = { "/cache/josh" = railway_volume.josh_cache.name }
  wait_for_deployment      = { timeout = "15m" }
  depends_on               = [railway_service.web]
}

resource "railway_custom_domain" "web" {
  provider       = railwayc
  domain         = var.web_domain
  environment_id = var.environment_id
  service_id     = railway_service.web.railway_id
  target_port    = 3000
}

resource "railway_custom_domain" "gateway" {
  provider       = railwayc
  domain         = var.gateway_domain
  environment_id = var.environment_id
  service_id     = railway_service.gateway.railway_id
  target_port    = 8080
}
```

Sorties :

| Sortie | Contenu |
|---|---|
| `dns_records` | Table prête pour le module `dns` : pour chaque domaine, un CNAME (`name` = `host_label`, ou `@` s'il est vide ; `data` = `dns_record_value`) et un TXT (`name` = `verification_host_label`, `data` = `verification_record_value`), `ttl = 600` |
| `service_ids` | Identifiants Railway de `web` et `gateway` |
| `deployed_images` | Les deux empreintes appliquées (lues par la chaîne pour le retour arrière) |
| `internal_api_secret` | Secret partagé (marqué secret) |

Points d'attention :

- **Réseau privé** : la passerelle appelle le site par `http://web.railway.internal:3000`, en
  HTTP simple, sans sortir du projet. Le site écoute sur `::` : les environnements Railway
  anciens ne résolvent ce nom qu'en IPv6.
- **Volume et utilisateur** : Railway monte un volume avec les droits de `root`, alors que
  l'image tourne sous l'utilisateur `git` (2001). `RAILWAY_RUN_UID=0` est le contournement
  documenté par Railway. L'alternative, à la main du lot passerelle, est un point d'entrée qui
  corrige les droits puis quitte `root`.
- **Format des deux enregistrements** : `verification_host_label` et `verification_record_value`
  sont repris tels quels. La première application en préproduction affiche ces valeurs dans le
  plan ; si Railway attend une forme différente (nom complet plutôt que relatif), la correction
  tient en une ligne dans le calcul de `dns_records`. Le contrôle de l'étape de vérification
  (§7.2) le détecte : le domaine ne passe pas à « vérifié ».
- **Limite de domaines** : 2 par service en offre Hobby, 20 en Pro ; un seul est utilisé par service.

### 6.3 Module `infra/modules/dns`

Entrées : `zone` (`gitfacet.com`), `records` (table de `{ name, type, data, ttl }`, `ttl` par
défaut 600). Deux validations : pas de CNAME sur `@` ; `ttl` entre 600 et 86 400.

```hcl
provider "restapi" {
  alias                 = "godaddy"
  uri                   = "https://api.godaddy.com/v3/domains"
  bearer_token          = var.godaddy_api_token
  id_attribute          = "recordId"
  write_returns_object  = true
  create_returns_object = true
  rate_limit            = 1
  headers               = { Accept = "application/json", "Content-Type" = "application/json" }
}

resource "restapi_object" "record" {
  provider     = restapi.godaddy
  for_each     = var.records
  path         = "/zones/${var.zone}/dns-records"
  id_attribute = "recordId"
  data = jsonencode({
    name = each.value.name
    type = each.value.type
    data = each.value.data
    ttl  = each.value.ttl
  })
  read_path = "/zones/${var.zone}/dns-records"
  read_search = {
    search_key   = "recordId"
    search_value = "{id}"
    results_key  = "items"
    query_string = "type=${each.value.type}&name=${urlencode(each.value.name)}&pageSize=100"
  }
  update_method           = "PUT"
  update_path             = "/zones/${var.zone}/dns-records/{id}"
  destroy_method          = "DELETE"
  destroy_path            = "/zones/${var.zone}/dns-records/{id}"
  ignore_server_additions = true
}
```

Le bloc `provider` est dans la racine ; le module le reçoit par
`providers = { restapi.godaddy = restapi.godaddy }`. Sortie : `record_ids`.

Un enregistrement déjà présent se reprend par
`tofu import 'module.dns.restapi_object.record["<clé>"]' /zones/gitfacet.com/dns-records/<recordId>`.

### 6.4 Module `infra/modules/clerk`

Entrées : `env_name`, `gateway_public_url`, `manage_instance_settings` (défaut `false`),
`jwt_template_name` (défaut `null`), `e2e_tenants` (table, défaut vide).

| Ressource | Condition | Détail |
|---|---|---|
| `clerk_application_settings.this` | `manage_instance_settings` | `enable_organizations = true`. Unique par instance : une seule racine par instance Clerk l'active (`staging` pour l'instance de test, `prod` pour celle de production). |
| `clerk_oauth_application.gfct` | toujours | `name = "gfct-<env>"`, `callback_url = "http://127.0.0.1/callback"`, `scopes = "openid profile email offline_access"`, `public = true`, `consent_screen_enabled = false`, `ignore_changes = [scopes]` (Clerk réordonne la liste) |
| `terraform_data.gfct_pkce` | toujours | Lance `clerk-oauth-app-ensure.sh` (§2.1) à la création et quand le client change |
| `clerk_jwt_template.git` | `jwt_template_name` défini | `lifetime = 3600` ; champs `aud` = adresse publique de la passerelle, `email`, `email_verified`, `org_id` (modèles `{{user.primary_email_address}}`, `{{user.email_verified}}`, `{{org.id}}`) |
| `clerk_organization.e2e`, `clerk_user.e2e`, `clerk_organization_membership.e2e` | une par entrée de `e2e_tenants` | Comptes sans mot de passe (`skip_password_requirement`), rôle `org:admin` |

Sorties : `gfct_client_id`, `oidc_discovery_url`, `e2e_org_ids`, `e2e_user_ids`.

L'instance de test est partagée par la démo et la préproduction : le modèle de jeton s'appelle
donc `git-acl-staging` (et non `git-acl`), et le site reçoit `CLERK_GIT_JWT_TEMPLATE=git-acl-staging`.

### 6.5 Module `infra/modules/github`

Entrées : `repository`, `environment`, `reviewer_user_ids` (défaut vide), `environment_variables`,
`environment_secrets`, `manage_main_ruleset` (défaut `false`), `require_pull_request` (défaut `false`).

| Ressource | Détail |
|---|---|
| `github_repository_environment.this` | `reviewers { users }` seulement si la liste n'est pas vide ; `prevent_self_review = false` (un seul développeur : sinon personne ne peut valider) ; `can_admins_bypass = false` |
| `github_repository_environment_deployment_policy.main` | Seule `main` déploie |
| `github_actions_environment_variable.this` | Adresses publiques, identifiant du client OAuth, émetteur |
| `github_actions_environment_secret.this` | Secrets propres à l'environnement |
| `github_repository_ruleset.main` | Si `manage_main_ruleset` : suppression et réécriture d'historique interdites (§5.4) |

Chaque racine a une variable `manage_github` (défaut `true`) : à `false`, le module n'est pas
appelé, ce qui permet d'avancer avant la création d'`INFRA_GITHUB_TOKEN`.

### 6.6 Racines `staging` et `prod`

| | `staging` | `prod` |
|---|---|---|
| Site | `https://staging.gitfacet.com` | `https://gitfacet.com` (décision D1) |
| Passerelle | `https://git-staging.gitfacet.com` | `https://git.gitfacet.com` |
| Instance Clerk | de test (`ins_3NFg8OEVXYDIxFN6EBaee3jfaoi`) | de production (décision D4) |
| `OIDC_ISSUER` | `https://glorious-leech-9328.clerk.accounts.dev` | `https://clerk.gitfacet.com` |
| Réglages d'instance Clerk | gérés ici | gérés ici |
| Organisations et comptes de test | `e2e-tenant-a`, `e2e-tenant-b` | aucun |
| Environnement GitHub | `staging`, sans validation | `production`, validation par Antoine |
| App GitHub | `GitFacet Staging` (privée) | `GitFacet` (publique) |

Variables de la passerelle : `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_CLI_CLIENT_ID`,
`OIDC_AUDIENCES` et `PUBLIC_URL` (adresse publique de la passerelle).

Variables du site : `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `NEXT_PUBLIC_CLERK_SIGN_IN_URL=/sign-in`,
`NEXT_PUBLIC_CLERK_SIGN_UP_URL=/sign-up`, `CLERK_GIT_JWT_TEMPLATE`, `GITACL_PUBLIC_URL` ;
secrets : `CLERK_SECRET_KEY` et les cinq valeurs de l'App GitHub.

Enregistrements DNS de l'instance Clerk de production : cinq CNAME (`clerk`, `accounts`,
`clkmail`, `clk._domainkey`, `clk2._domainkey`) dont les cibles ne sont lisibles que dans le
tableau de bord Clerk, faute de clé de plateforme. Antoine les copie une fois dans la variable
`clerk_dns_records` de la racine `prod`, que le module `dns` applique avec les autres.

Domaine racine : tant que D1 n'est pas tranchée, le plan de `prod` s'arrête sur la validation
« pas de CNAME sur `@` », avec ce message. `infra/scripts/railway-domain-status.sh` affiche le
type d'enregistrement que Railway demande réellement pour un domaine déjà créé, ce que le
fournisseur ne montre pas.

### 6.7 Ce que l'infrastructure attend des lots applicatifs

Ces éléments n'existent pas encore dans le dépôt ; ils ne sont pas du ressort de ce lot.

| Attendu | État actuel | Conséquence |
|---|---|---|
| Image `gateway-saas` : passerelle à plusieurs dépôts, lisant `INTERNAL_API_URL`, `INTERNAL_API_SECRET`, `JOSH_POOL_MAX_WORKERS`, `JOSH_CACHE_DIR` | `server/` ne sert qu'un dépôt (`GITACL_REPO`) | `cd-saas` lit le chemin du Dockerfile dans une variable ; tant qu'il manque, la chaîne s'arrête à la construction |
| Site compatible avec un Postgres ordinaire | `web/lib/server/db.ts` utilise `@neondatabase/serverless`, qui ne parle qu'à Neon | Le site ne démarre pas sur le Postgres de Railway sans ce changement |
| Routes `/api/github/callback` et `/api/github/webhook`, jetons d'installation | `getRepoToken` lève « not implemented » | Les tests à deux locataires sur dépôts privés échouent tant que ce n'est pas fait |

## 7. Chaînes

### 7.1 `.github/workflows/infra-ci.yml`

Déclencheurs : demande de fusion touchant `infra/**` ou ce fichier ; push sur `main` (mêmes
chemins) ; lancement manuel. Permissions : `contents: read`, `pull-requests: write`.
Concurrence : `infra-ci-${{ github.ref }}`, annulation des exécutions dépassées sur demande de
fusion.

| Travail | Contenu | Secrets |
|---|---|---|
| `static` | `tofu fmt -check -recursive infra` ; pour chaque racine `tofu init -backend=false` puis `tofu validate` ; `shellcheck` sur `infra/**/*.sh` ; `jq -e . infra/github-app/manifest.json` | aucun |
| `security` | `trivy config --exit-code 1 --severity HIGH,CRITICAL infra` | aucun |
| `dry-run` | `bash infra/tests/dry-run.sh` (§9 du cahier des charges) | aucun |
| `plan` (matrice `oss-demo`, `staging`, `prod`) | `create-tfstate-db.sh --print-only`, `tofu init`, `tofu plan -lock-timeout=5m -out=plan.bin`, résumé publié en commentaire | tous |

Le travail `plan` ne tourne pas pour une demande venant d'une copie externe du dépôt
(`github.event.pull_request.head.repo.full_name == github.repository`) : les secrets n'y sont
pas disponibles. Le plan de `prod` a besoin des clés Clerk de production. Il les lit dans
un environnement GitHub séparé, `production-plan`, sans validation humaine, qui ne contient que
ces clés : passer par `production` ferait attendre une validation à chaque demande de fusion.
Contrepartie assumée : toute branche du dépôt peut lire ces deux clés dans un workflow.

Les images à planifier sont celles déjà déployées (`tofu output -json deployed_images`), ou une
valeur d'attente au tout premier plan.

### 7.2 `.github/workflows/cd-saas.yml`

Déclencheurs : `workflow_run` sur `ci` réussi sur `main` ; lancement manuel avec les entrées
`gateway_image`, `web_image_staging`, `web_image_production` et `target` (redéploiement
d'empreintes existantes, donc retour arrière à la main). Concurrence : `cd-saas`, sans annulation. Permissions : `contents: read`,
`packages: write`, `actions: read`.

```text
build ──► deploy-staging ──► e2e-staging ──► deploy-production ──► verify-production
                                 │ échec                                │ échec
                                 ▼                                      ▼
                          rollback-staging                      rollback-production
```

| Travail | Contenu |
|---|---|
| `build` | Pour `gateway-saas` et `web` (variante préproduction) : construction avec `docker/build-push-action` (`push: false`, `load: true`), `docker login ghcr.io` avec le jeton du workflow, `docker push ghcr.io/eltonio450/gitfacet-<nom>:<étiquette>`, lecture de l'empreinte, puis preuve que l'image est **privée** : un tirage anonyme doit être refusé (sinon échec). Sorties : les deux références `…@sha256:…`. |
| `deploy-staging` (environnement `staging`) | Relève les empreintes actuelles (`tofu output`), puis `tofu apply -auto-approve` avec les nouvelles. L'application lance les migrations (commande avant déploiement du site) et attend les deux déploiements. |
| `e2e-staging` | `tests/e2e/smoke-deployed.sh` sur les deux adresses ; `railway-domain-status.sh` attend domaine vérifié et certificat valide (30 minutes au plus, utile à la première mise en place) ; `tests/e2e/run-saas-tenants.sh` (ci-dessous). |
| `rollback-staging` | Si `e2e-staging` échoue : `tofu apply` avec les empreintes relevées avant. |
| `deploy-production` (environnement `production`) | Attend la validation d'Antoine, construit la variante production du site depuis le même commit, puis `tofu apply` de `prod` avec **l'empreinte de passerelle validée en préproduction** et celle du site de production. |
| `verify-production` | `smoke-deployed.sh` sur les adresses de production. Aucun test qui écrit. |
| `rollback-production` | Si la vérification échoue : `tofu apply` avec les empreintes précédentes. |

Le site est construit une fois par environnement, la passerelle une seule fois. Next.js fige
les variables `NEXT_PUBLIC_*` (dont la clé publique Clerk, qui diffère entre les deux instances)
dans le code au moment de la construction : une image du site ne peut donc pas servir aux deux
environnements. Les deux variantes sortent du même commit et du même Dockerfile ; seule la
passerelle est promue à l'octet près.

Interrupteur : tant que la variable de dépôt `SAAS_CD_ENABLED` ne vaut pas `true`, `cd-saas`
se termine tout de suite avec une simple annonce. Sans cela, chaque commit sur `main`
échouerait tant que les lots applicatifs du §6.7 ne sont pas livrés.

Migrations : `infra/scripts/migrate.sh`, copié dans l'image du site, s'exécute avant chaque
déploiement, dans le réseau privé. Il prend un verrou consultatif, crée la table
`schema_migrations` si besoin et applique dans l'ordre chaque fichier de `web/db/migrations/`
non encore noté, un fichier par transaction. Un échec fait échouer le déploiement : l'ancienne
version reste en service. Une migration n'est pas annulée par un retour arrière d'image : elle
doit rester compatible avec la version précédente.

`tests/e2e/run-saas-tenants.sh` (préproduction seulement) :

1. Remise à zéro par push forcé de `gitfacet/e2e-tenant-a` et `gitfacet/e2e-tenant-b`
   (`CD_E2E_GITHUB_TOKEN`), avec le même arbre de départ que §5.3 et un marqueur propre à
   chaque locataire. Même verrou et même étape `if: always()` que `cd-e2e-live`.
2. Jeton de chaque compte de test par `clerk-mint-git-token.sh` : création d'une session par
   l'API Clerk (possible sur une instance de test seulement), puis jeton du modèle `git-acl-staging`.
3. Contrôles : chaque locataire clone son dépôt en vue filtrée ; **aucun ne peut lire ni écrire
   le dépôt de l'autre** (404 ou 403, jamais de contenu) ; push autorisé et push refusé chez
   chacun, vérifiés par clone direct ; aucun marqueur de l'autre locataire dans ce qui est reçu.

Si la validation humaine n'est pas disponible (décision D2), `deploy-production` est remplacé
par un lancement manuel de `cd-saas` avec les empreintes et l'entrée `target: production`.

## 8. App GitHub

Le manifeste `infra/github-app/manifest.json` décrit l'App de production : nom `GitFacet`,
site `https://gitfacet.com`, retour OAuth et adresse de configuration
`https://gitfacet.com/api/github/callback`, notifications vers
`https://gitfacet.com/api/github/webhook`, publique, droits `contents: write` et
`metadata: read`.

Deux écarts volontaires avec la demande :

- **`default_events` est vide.** GitHub envoie `installation` et `installation_repositories` à
  toute App sans abonnement, et rejette un manifeste qui les liste (« Default events
  unsupported »). Le site les reçoit quand même.
- **`request_oauth_on_install` vaut `false`.** À `true`, GitHub ignore l'adresse de
  configuration ; les deux adresses étant identiques, le retour d'installation arrive bien sur
  `/api/github/callback`, avec `installation_id` et `setup_action`.

Création, une action par environnement, par `infra/github-app/create-app.sh <staging|production>` :

1. Le script prépare le manifeste. Production : tel quel. Préproduction : nom
   `GitFacet Staging`, adresses en `staging.gitfacet.com`, `public: false`. Il ajoute
   `redirect_url: http://127.0.0.1:8765/created`.
2. Il ouvre une page locale qui envoie le manifeste à
   `https://github.com/organizations/gitfacet/settings/apps/new?state=<aléa>` (champ `manifest`).
3. Antoine clique sur « Create GitHub App ». GitHub revient sur la page locale avec un `code`.
4. Le script vérifie `state`, échange le code (`POST /app-manifests/{code}/conversions`, valable
   une heure) et reçoit identifiant, clé privée, secret des notifications, identifiant et secret
   du client.
5. Il écrit ces cinq valeurs dans les secrets de l'environnement GitHub correspondant
   (`gh secret set --env`), sans les afficher, puis affiche l'adresse d'installation de l'App.

Les adresses du manifeste de production suivent la décision D1 : si le site passe sur
`www.gitfacet.com`, les quatre adresses du manifeste changent avant la création.

## 9. Cohérence avec `tests/ci/verify-dist-and-workflows.sh`

Le script contrôle tous les fichiers de `.github/workflows/`. Règles actuelles et respect par
les nouveaux workflows :

| Règle | Respect |
|---|---|
| `actionlint` passe sur tous les workflows | À vérifier pour les trois nouveaux |
| `ci.yml`, `cd-dist.yml`, `cd-railway.yml` existent | Aucun n'est renommé |
| Tout téléchargement d'artefact avec `run-id` exige `permissions.actions: read` au niveau du workflow | `cd-e2e-live`, `cd-railway` et `cd-saas` le déclarent |
| Toute étape `docker/build-push-action` a `push: false` | Choix C6 : `cd-saas` pousse par `docker push` |
| `cd-dist` : `contents: write` et `include-hidden-files: true` | `cd-dist.yml` n'est pas modifié |
| `ci.yml` : `e2e-core` et `e2e-oidc-cli` installent Rust | `ci.yml` ne perd rien |

Règles ajoutées par la vague 2 (le script devient plus strict, jamais plus souple) :

1. `cd-e2e-live.yml` : groupe de concurrence `cd-e2e-live-github`, `cancel-in-progress: false`,
   une étape `if: always()` contenant `--reset-only`.
2. `cd-railway.yml` : son `workflow_run` cite `cd-e2e-live` ; il ne référence plus
   `secrets.RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID` ni `RAILWAY_ENVIRONMENT_ID`.
3. Aucun `docker push` vers autre chose que `ghcr.io/` dans un workflow.
4. `cd-saas.yml` : les travaux de production déclarent `environment: production`.
5. Les réglages du service `gateway` de `infra/envs/oss-demo` égalent ceux de
   `dist/railway/railway.toml` (chemin de santé, délai, politique de redémarrage, essais).
6. `infra/github-app/manifest.json` : JSON valide, `default_events` vide, `public` vrai,
   droits exactement `contents: write` et `metadata: read`.

## 10. Limites connues

| Limite | Effet | Parade |
|---|---|---|
| `lachieh/railway` est en `0.1.0` | Risque de régression à la première montée de version | Version exacte, fichier de verrouillage versionné, plan sur chaque demande de fusion ; l'interface du module ne dépend pas du fournisseur |
| Le fournisseur communautaire suppose un CNAME et ne rend pas le type demandé | Domaine racine non traité | Validation explicite et script d'état (§6.6) |
| GoDaddy : pas de CNAME à la racine | `gitfacet.com` ne peut pas pointer vers Railway | Décision D1 |
| Clerk sans clé de plateforme | Domaine de production et ses enregistrements DNS hors d'OpenTofu | Variable `clerk_dns_records` remplie une fois |
| Fournisseur Clerk : ni `redirect_uris` ni `pkce_required` | Client OAuth incomplet à la création | Script de complément vérifié (§2.1) |
| Concurrence GitHub : une seule exécution en attente par groupe | Une exécution intermédiaire peut être remplacée avant de démarrer | Acceptable : le dernier commit est toujours testé ; verrou distant en plus |
| Trois workflows enchaînés au plus | Pas de quatrième maillon après `cd-railway` | Vérification intégrée au déploiement |
| Railway : pas de refus d'une application concurrente | Deux applications simultanées s'écrasent | Verrou d'état et groupes de concurrence |
| Dépôt privé sur compte personnel | Validation humaine et règles soumises à l'offre GitHub | Décision D2 |
| Durée de cache DNS minimale de 600 s et émission du certificat | Première mise en place de 10 minutes à une heure | Attente de 30 minutes dans la vérification, relance sans effet de bord |
