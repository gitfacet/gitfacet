# Cahier des charges — lot `Opus-Infra` (vague 2)

Ce document dit quoi créer, quoi modifier, dans quel ordre, et comment prouver que c'est
terminé. Les raisons de chaque choix sont dans
[`infra-iac-cicd-blueprint.md`](infra-iac-cicd-blueprint.md), cité ici « plan directeur » ;
les renvois `§n` pointent vers ses sections.

Vocabulaire : **OpenTofu** (`tofu`) est l'outil d'infrastructure déclarative ; une **racine**
est un dossier `infra/envs/<nom>/` appliqué d'un bloc ; une **empreinte** est l'identifiant
`sha256:…` d'une image Docker.

## 1. Règles du lot

1. Ne rien appliquer sur les vrais services depuis un poste : toute création réelle passe par
   les workflows. Le lot se prouve par les commandes du §10 et par l'essai à blanc du §9.
2. Ne jamais afficher, journaliser ni écrire dans un fichier versionné la valeur d'un secret.
   Les scripts masquent ce qu'ils lisent (`::add-mask::` sous GitHub Actions).
3. Ne jamais assouplir une règle de `tests/ci/verify-dist-and-workflows.sh` : on en ajoute.
4. `cd-dist.yml` et `ci.yml` ne changent pas, sauf l'ajout d'étapes de contrôle indiqué au §8.
5. Chaque sous-lot (A à E) est une demande de fusion séparée, dans l'ordre. A et C sont
   indépendants et peuvent avancer en parallèle ; B dépend de A et C ; D et E dépendent de A.
6. Les scripts shell commencent par `set -euo pipefail`, passent `shellcheck` sans exception
   globale, et n'acceptent un secret que par variable d'environnement, jamais en argument.

## 2. Outils et versions

| Outil | Version | Où elle est fixée |
|---|---|---|
| OpenTofu | `1.13.11` | `infra/versions.tofu.env` (`OPENTOFU_VERSION`), lue par les workflows |
| Trivy (analyse de configuration) | dernière version stable à la date du lot, épinglée | `infra/versions.tofu.env` (`TRIVY_VERSION`) |
| `lachieh/railway` | `= 0.1.0` | `versions.tf` des modules et racines |
| `terraform-community-providers/railway` | `~> 0.6.3`, nom local `railwayc` | idem |
| `buildwithdeck/clerk` | `~> 0.7.3` | idem |
| `Mastercard/restapi` | `~> 3.0.0` | idem |
| `integrations/github` | `~> 6.13` | idem |
| `hashicorp/random` | `~> 3.9` | idem |
| Rust | celle de `ci.yml` (`RUST_TOOLCHAIN`) | `ci.yml` |

Chaque racine versionne son fichier de verrouillage, produit par
`tofu providers lock -platform=linux_amd64 -platform=darwin_arm64`.

## 3. Arborescence : à créer (C) et à modifier (M)

```text
C  infra/README.md
C  infra/versions.tofu.env
C  infra/bootstrap/create-tfstate-db.sh
C  infra/modules/clerk/{versions,variables,main,outputs}.tf
C  infra/modules/railway/{versions,variables,main,outputs}.tf
C  infra/modules/dns/{versions,variables,main,outputs}.tf
C  infra/modules/github/{versions,variables,main,outputs}.tf
C  infra/envs/oss-demo/{backend,providers,variables,main,outputs}.tf
C  infra/envs/oss-demo/.terraform.lock.hcl
C  infra/envs/staging/{backend,providers,variables,main,outputs}.tf
C  infra/envs/staging/.terraform.lock.hcl
C  infra/envs/prod/{backend,providers,variables,main,outputs}.tf
C  infra/envs/prod/.terraform.lock.hcl
C  infra/scripts/railway-gql.sh
C  infra/scripts/railway-ids.sh
C  infra/scripts/railway-domain-status.sh
C  infra/scripts/clerk-oauth-app-ensure.sh
C  infra/scripts/clerk-mint-git-token.sh
C  infra/scripts/godaddy-dns-audit.sh
C  infra/scripts/migrate.sh
C  infra/scripts/tofu-env.sh
C  infra/docker/web.Dockerfile
C  infra/github-app/create-app.sh
   infra/github-app/manifest.json            (existe, ne pas modifier)
C  infra/tests/mock-apis.py
C  infra/tests/dns-fixture/main.tf
C  infra/tests/dry-run.sh

C  .github/workflows/cd-e2e-live.yml
C  .github/workflows/infra-ci.yml
C  .github/workflows/cd-saas.yml
M  .github/workflows/cd-railway.yml
M  .github/workflows/ci.yml                  (une étape ajoutée, §8)

C  tests/e2e/run-cd-live-github.sh
C  tests/e2e/live/seed.sh
C  tests/e2e/live/SEED_SHA
C  tests/e2e/live/fake-browser.sh
C  tests/e2e/smoke-deployed.sh
C  tests/e2e/run-saas-tenants.sh
M  tests/e2e/oidc/mock-idp.py
M  tests/e2e/README.md
M  tests/ci/verify-dist-and-workflows.sh

M  cli/Cargo.toml                            (+ Cargo.lock)
M  dist/railway/README.md                    (section 4)
M  .gitignore                                (.terraform/, *.tfplan, plan.bin)
```

Aucun fichier `*.tfvars` contenant une valeur réelle n'est versionné : les valeurs non
secrètes ont une valeur par défaut dans `variables.tf`, les secrets viennent de `TF_VAR_*`.

## 4. Sous-lot A — socle `infra/`

### 4.1 `infra/scripts/railway-gql.sh`

Fonction partagée (fichier à inclure par `source`). `railway_gql '<requête>' '<variables JSON>'` :

- envoie à `${RAILWAY_GRAPHQL_ENDPOINT:-https://backboard.railway.com/graphql/v2}` avec
  `Authorization: Bearer $RAILWAY_API_TOKEN` ;
- échoue si le code HTTP n'est pas 200 **ou** si la réponse contient `errors` (l'API répond 200
  même en erreur) ; écrit alors le message d'erreur, jamais la requête ni le jeton ;
- réessaie trois fois, avec attente croissante, sur 429 et 5xx.

### 4.2 `infra/bootstrap/create-tfstate-db.sh`

Spécification complète au §3.3 du plan directeur. Interface :

```text
create-tfstate-db.sh [--print-only] [--print]
  RAILWAY_API_TOKEN          obligatoire
  RAILWAY_WORKSPACE_ID       défaut 0bd3c23c-5f19-401e-9671-801c378e8e30
  TFSTATE_PROJECT_NAME       défaut gitfacet-tfstate
  RAILWAY_GRAPHQL_ENDPOINT   défaut API Railway
  TFSTATE_SKIP_WAIT=1        ne pas attendre la base (essai à blanc)
```

Exigences vérifiables :

1. Deux exécutions successives : la seconde n'envoie aucune mutation et rend la même adresse.
2. `--print-only` sur un espace sans projet : code de sortie 3 et message « base d'état
   absente : lancer le script sans --print-only ».
3. Le mot de passe n'est généré qu'à la création du service ; ensuite il est relu.
4. Sous GitHub Actions : `::add-mask::` du mot de passe et de l'adresse complète **avant**
   toute autre sortie, puis écriture de `PG_CONN_STR=…` dans `$GITHUB_ENV`.
5. Hors GitHub Actions, rien n'est affiché sans `--print`.

Point à confirmer à la première exécution réelle : le nom exact de l'image Postgres de Railway
(`ghcr.io/railwayapp-templates/postgres-ssl:17`). Si elle a changé, prendre l'image du modèle
Postgres officiel de Railway et le noter dans `infra/README.md`.

### 4.3 `infra/scripts/tofu-env.sh`

À inclure par `source` avant tout `tofu`. Exporte, depuis les secrets présents :
`TF_VAR_railway_token`, `CLERK_API_KEY`, `TF_VAR_clerk_secret_key`, `TF_VAR_godaddy_api_token`,
`GITHUB_TOKEN` (depuis `INFRA_GITHUB_TOKEN`), `TF_VAR_ghcr_pull_token`,
`TF_VAR_ghcr_pull_username`, `TF_VAR_github_app` (objet JSON bâti avec `jq` depuis les cinq
secrets de l'App), `TF_IN_AUTOMATION=1`, `TF_INPUT=0`. Si `INFRA_GITHUB_TOKEN` est vide :
`TF_VAR_manage_github=false`. Ne définit jamais `RAILWAY_TOKEN`.

### 4.4 Modules

Code de référence et tableaux d'entrées et de sorties : plan directeur §6.2 (`railway`), §6.3
(`dns`), §6.4 (`clerk`), §6.5 (`github`). Compléments obligatoires :

**`modules/railway/versions.tf`** — deux fournisseurs Railway sous deux noms :

```hcl
terraform {
  required_version = ">= 1.11"
  required_providers {
    railway  = { source = "lachieh/railway", version = "= 0.1.0" }
    railwayc = { source = "terraform-community-providers/railway", version = "~> 0.6.3" }
    random   = { source = "hashicorp/random", version = "~> 3.9" }
  }
}
```

**`modules/railway/outputs.tf`** :

```hcl
locals {
  domains = { web = railway_custom_domain.web, gateway = railway_custom_domain.gateway }
}

output "dns_records" {
  value = merge(
    { for k, d in local.domains : "${k}-route" => {
      name = d.host_label == "" ? "@" : d.host_label
      type = "CNAME"
      data = d.dns_record_value
      ttl  = 600
    } },
    { for k, d in local.domains : "${k}-verify" => {
      name = d.verification_host_label
      type = "TXT"
      data = d.verification_record_value
      ttl  = 600
    } },
  )
}

output "deployed_images" {
  value = { gateway = var.gateway_image, web = var.web_image }
}
```

**`modules/dns/versions.tf`** :

```hcl
terraform {
  required_providers {
    restapi = {
      source                = "Mastercard/restapi"
      version               = "~> 3.0.0"
      configuration_aliases = [restapi.godaddy]
    }
  }
}
```

**`modules/dns/variables.tf`** — les deux validations :

```hcl
variable "records" {
  type = map(object({
    name = string
    type = string
    data = string
    ttl  = optional(number, 600)
  }))
  validation {
    condition     = alltrue([for r in values(var.records) : !(r.type == "CNAME" && r.name == "@")])
    error_message = "GoDaddy v3 refuse un CNAME à la racine de la zone (name = \"@\") : voir la décision D1 du plan directeur."
  }
  validation {
    condition     = alltrue([for r in values(var.records) : r.ttl >= 600 && r.ttl <= 86400])
    error_message = "GoDaddy v3 impose 600 <= ttl <= 86400."
  }
}
```

**`modules/clerk/main.tf`** — le complément du client OAuth :

```hcl
resource "terraform_data" "gfct_pkce" {
  triggers_replace = [clerk_oauth_application.gfct.id, "http://127.0.0.1/callback"]
  provisioner "local-exec" {
    command = "${path.module}/../../scripts/clerk-oauth-app-ensure.sh"
    environment = {
      OAUTH_APPLICATION_ID = clerk_oauth_application.gfct.id
      REDIRECT_URI         = "http://127.0.0.1/callback"
    }
  }
}
```

Le script lit `CLERK_API_KEY` dans l'environnement du processus `tofu` ; la clé n'apparaît donc
ni dans la configuration ni dans l'état.

### 4.5 Scripts Clerk et GoDaddy

**`clerk-oauth-app-ensure.sh`** — entrées `CLERK_API_KEY`, `OAUTH_APPLICATION_ID`,
`REDIRECT_URI`, `CLERK_API_URL` (défaut `https://api.clerk.com`).

1. `GET /v1/oauth_applications/{id}`.
2. Si `pkce_required` est faux ou si `redirect_uris` n'est pas exactement `[REDIRECT_URI]` :
   `PATCH` avec ces deux champs.
3. Relecture ; code de sortie 1 si l'un des deux champs n'a pas la valeur attendue, ou si
   `public` est faux.

**`godaddy-dns-audit.sh <zone>`** — lecture seule, entrée `GODADDY_API_TOKEN`,
`GODADDY_API_URL` (défaut `https://api.godaddy.com/v3/domains`). Parcourt toutes les pages
(`pageSize=100`), affiche un tableau `nom / type / valeur / durée / recordId`, et sort en
code 2 s'il trouve un enregistrement sur un nom que les racines veulent créer (`@`, `www`,
`git`, `staging`, `git-staging`, `demo`, `clerk`, `accounts`), avec la commande `tofu import`
prête à copier.

**`railway-ids.sh <projet> <environnement> <service>`** — affiche trois lignes
`RAILWAY_PROJECT_ID=…`, `RAILWAY_ENVIRONMENT_ID=…`, `RAILWAY_SERVICE_ID=…` (les ajoute à
`$GITHUB_ENV` sous Actions). Recherche par nom exact dans l'espace de travail ; code 4 si un
nom est introuvable ou en double.

**`railway-domain-status.sh <projet> <environnement> <service> <domaine> [--wait <secondes>]`** —
affiche pour chaque enregistrement demandé par Railway : nom, type (`recordType`), valeur
attendue, valeur vue, état ; puis l'état de vérification et celui du certificat. Avec `--wait`,
réinterroge toutes les 30 s jusqu'à « vérifié » et certificat valide, sinon code 5.

### 4.6 Validation du sous-lot A

Commandes 1 à 4 et 7 du §10. Aucun secret n'est nécessaire.

## 5. Sous-lot B — démo open source

Dépend de A et de C. Spécification : plan directeur §4.

### 5.1 `infra/envs/oss-demo/`

`backend.tf` : `backend "pg" { schema_name = "oss_demo" }`.

`providers.tf` : `railway` et `railwayc` avec `token = var.railway_token` ; `clerk {}` ;
`github { owner = var.github_owner }` ; `restapi` alias `godaddy` (bloc du §6.3).

`variables.tf` :

| Variable | Défaut |
|---|---|
| `railway_token`, `godaddy_api_token` | aucun (secrets) |
| `workspace_id` | `0bd3c23c-5f19-401e-9671-801c378e8e30` |
| `zone` | `gitfacet.com` |
| `demo_domain` | `demo.gitfacet.com` |
| `demo_github_repo` | aucun : à fournir (décision D5) |
| `oidc_issuer` | `https://glorious-leech-9328.clerk.accounts.dev` |
| `github_owner`, `github_repository` | `eltonio450`, `git-acl` |
| `manage_github` | `true` |

`main.tf` : les ressources du tableau §4.1. Le service :

```hcl
resource "railway_service" "gateway" {
  environment_id = railway_project.this.default_environment_id
  name           = "gateway"
  source         = { empty = {} }
  build          = { builder = "DOCKERFILE", dockerfile_path = "Dockerfile" }
  deploy = {
    healthcheck_path           = "/ready"
    healthcheck_timeout        = 60
    restart_policy_type        = "ON_FAILURE"
    restart_policy_max_retries = 10
  }
  variables = {
    IDENTITY_PROVIDER  = "oidc"
    OIDC_ISSUER        = var.oidc_issuer
    OIDC_CLI_CLIENT_ID = module.clerk.gfct_client_id
    PUBLIC_URL         = "https://${var.demo_domain}"
    GITHUB_REPO        = var.demo_github_repo
    PORT               = "8080"
  }
  preserve_variables = ["GITHUB_TOKEN"]
}
```

Pas de `wait_for_deployment` : ce service n'a rien à déployer tant que `railway up` n'a pas
tourné. Le domaine et le DNS n'utilisent pas le module `railway` (réservé au SaaS) : une
ressource `railway_custom_domain` (fournisseur `railwayc`) et un appel au module `dns`.

`outputs.tf` : `project_id`, `environment_id`, `service_id`, `gfct_client_id`, `public_url`,
`dns_records`.

### 5.2 `cd-railway.yml` (modification)

État cible :

```yaml
name: cd-railway
on:
  workflow_run:
    workflows: [cd-e2e-live]
    types: [completed]
    branches: [main]
  workflow_dispatch:
permissions:
  actions: read
  contents: read
concurrency:
  group: cd-railway
  cancel-in-progress: false
```

Étapes du travail `deploy` (condition : lancement manuel ou `cd-e2e-live` réussi) :

1. `actions/checkout` au commit testé.
2. Lancement par `workflow_run` : `actions/download-artifact` de `dist-release` avec
   `run-id: ${{ github.event.workflow_run.id }}` vers `dist/release`. Lancement manuel :
   `./dist/assemble.sh dist/release`.
3. Si `secrets.RAILWAY_API_TOKEN` est vide : annonce, fin en succès.
4. `infra/scripts/railway-ids.sh gitfacet-oss-demo production gateway`.
5. `npm i -g @railway/cli`, puis
   `railway up --ci --path-as-root --project "$RAILWAY_PROJECT_ID" --environment "$RAILWAY_ENVIRONMENT_ID" --service "$RAILWAY_SERVICE_ID" --message "<sha court>" dist/release`,
   avec le jeton exporté sous le nom `RAILWAY_API_TOKEN` seulement.
6. `bash tests/e2e/smoke-deployed.sh https://demo.gitfacet.com`.

Point à confirmer à la première exécution : que `railway up` accepte un jeton d'espace de
travail passé par `RAILWAY_API_TOKEN`. Repli déjà prévu dans le workflow (étape conditionnelle,
désactivée par défaut par la variable de dépôt `RAILWAY_UP_USE_PROJECT_TOKEN`) : créer un jeton
de projet à la volée par la mutation `projectTokenCreate`, le masquer, et l'exporter sous
`RAILWAY_TOKEN` pour la seule étape `railway up`.

### 5.3 `tests/e2e/smoke-deployed.sh <adresse> [<émetteur attendu>] [<client attendu>]`

Sans secret. Jusqu'à 10 minutes de réessais (le DNS et le certificat peuvent tarder) :

1. `GET /healthz` et `GET /ready` : 200.
2. `GET /.well-known/oauth-protected-resource` : JSON citant l'émetteur attendu, s'il est donné.
3. `git ls-remote <adresse>/` sans identité : échec d'authentification (401), jamais de contenu.
4. Certificat valide pour le nom demandé (`curl` sans `-k`).

### 5.4 `dist/railway/README.md`

Section 4 réécrite : un seul secret (`RAILWAY_API_TOKEN`), identifiants retrouvés par nom,
chaîne `cd-dist → cd-e2e-live → cd-railway`. Les sections 1 à 3 gardent le mode d'emploi
manuel pour qui héberge sa propre instance.

### 5.5 Validation du sous-lot B

Commandes 1 à 7 du §10. Puis, après fusion, la liste de contrôle §4.3 et §4.4 du plan directeur.

## 6. Sous-lot C — test de bout en bout sur le vrai GitHub

Indépendant de A. Spécification : plan directeur §5.

### 6.1 `cli/Cargo.toml`

Ajouter `rustls-tls-native-roots` aux options de `reqwest` (en gardant `rustls-tls`), mettre à
jour `Cargo.lock`. Preuve : `gfct auth login` contre le faux fournisseur réussit avec
`SSL_CERT_FILE` pointant sur un fichier qui contient son autorité, et échoue sans.

### 6.2 `tests/e2e/oidc/mock-idp.py`

Ajouts, sans changer le comportement existant (`run-oidc-e2e.sh` doit passer tel quel) :

1. Table d'identités : `alice`, `bob`, `etienne` → `sub` (`user_<nom>`) et adresse
   (`<nom>@externe.example`, la convention déjà utilisée par `run-oidc-e2e.sh`).
2. `GET /authorize` sur le serveur HTTPS. Paramètres exigés : `response_type=code`,
   `client_id`, `redirect_uri` (doit commencer par `http://127.0.0.1:`), `state`,
   `code_challenge`, `code_challenge_method=S256` ; `nonce` et `login_hint` facultatifs.
   Réponse : 302 vers `redirect_uri?code=<aléa>&state=<state>`. Le code, à usage unique et
   valable 60 s, mémorise `client_id`, `redirect_uri`, `code_challenge`, `nonce`, identité
   (`login_hint`, sinon variable `MOCK_IDP_USER`, sinon `alice`). Paramètre manquant : 400.
3. `POST /oauth/token` avec `grant_type=authorization_code` : vérifie `code`, `client_id`,
   `redirect_uri` et que `base64url(sha256(code_verifier))` égale le `code_challenge` ; sinon
   `invalid_grant`. Rend `id_token` (`iss`, `sub`, `aud` = `client_id`, `email`,
   `email_verified`, `nonce`, `iat`, `exp` = +3600), `access_token`, `refresh_token`
   (`rt-<identité>`), `token_type`, `expires_in`.
4. `grant_type=refresh_token` : accepter aussi `rt-<identité>` et rendre un jeton pour cette
   identité ; `valid-refresh-token` garde exactement son comportement actuel.

### 6.3 `tests/e2e/live/`

- `seed.sh <dossier>` : construit l'arbre de départ du §5.3 et un commit unique avec
  `GIT_AUTHOR_NAME=GitFacet CD`, `GIT_AUTHOR_EMAIL=cd@gitfacet.test`, dates d'auteur et de
  validation `2026-01-01T09:00:00Z`, message `seed: état initial cd-e2e-live`, sans signature
  (`commit.gpgsign=false`), fins de ligne non converties (`core.autocrlf=false`). Affiche
  l'identifiant du commit.
- `SEED_SHA` : cet identifiant, sur une ligne. `seed.sh` échoue s'il obtient autre chose.
- `fake-browser.sh <adresse>` : remplace le navigateur. Ajoute `&login_hint=$FAKE_BROWSER_USER`
  à l'adresse reçue, puis `curl -sS -L --cacert "$FAKE_BROWSER_CA" --max-redirs 5`. Le dernier
  saut atteint l'écoute locale de `gfct`.

### 6.4 `tests/e2e/run-cd-live-github.sh`

Interface : sans argument, exécution complète ; `--reset-only`, remise à zéro et libération du
verrou. Entrées et scénarios L1a à L6 : plan directeur §5.3. Structure imposée :

1. Garde : `CD_E2E_GITHUB_TOKEN` vide → code 2. Masquer le jeton et `base64("x-access-token:<jeton>")`.
2. Fonctions `gh_git` (git direct vers GitHub, jeton dans l'en-tête par `GIT_CONFIG_COUNT`,
   `GIT_CONFIG_KEY_0`, `GIT_CONFIG_VALUE_0`, `GIT_TERMINAL_PROMPT=0`) et `gw_git <identité>`
   (git par la passerelle, avec le `GF_CONFIG_DIR` de l'identité).
3. `acquire_lock`, `release_lock` (référence `refs/locks/cd-e2e-live`, §5.2).
4. `reset_remote` : les quatre étapes de la remise à zéro.
5. Mise en place : faux fournisseur, fichiers de confiance, conteneur, connexions `gfct`.
6. Une fonction par scénario, appelée par `run_case <nom> <fonction>` qui compte réussites et
   échecs et continue après un échec (sauf échec de mise en place).
7. `trap` de sortie : journaux du conteneur dans `tests/e2e/.work/cd-live/`, arrêt du
   conteneur et du faux fournisseur. La remise à zéro finale reste à l'étape `if: always()`
   du workflow, pour qu'elle ait lieu même si le script est tué.

Journaux : chaque ligne passe par un filtre qui remplace le jeton et les jetons d'identité par
`***`.

Deux points à constater à la première exécution, sans conséquence sur la conception :

- Le texte exact du refus pour chaque cas L2 : le test exige `git-acl: refusé` et un code de
  sortie non nul, pas la suite du message.
- Le résultat de L4b (accepté ou refusé) : le test n'exige que les deux invariants.

### 6.5 `cd-e2e-live.yml`

En-tête et étapes : plan directeur §5.2. Détails :

- `timeout-minutes: 30` ; `runs-on: ubuntu-latest` (le mode `--network host` l'exige).
- Condition du travail :
  `github.event_name == 'workflow_dispatch' || github.event.workflow_run.conclusion == 'success'`.
- `gfct` : `cargo build --release --manifest-path cli/Cargo.toml`, binaire ajouté au `PATH`.
- L'étape `--reset-only` est `if: always()` et reçoit le jeton.
- La republication de `dist-release` est `if: success()`, avec `include-hidden-files: true` et
  `retention-days: 7`, comme dans `cd-dist.yml`.

### 6.6 Validation du sous-lot C

Commandes 3 à 6 et 8 du §10, plus une exécution manuelle de `cd-e2e-live` sur la branche
(`gh workflow run cd-e2e-live.yml --ref <branche>`), deux fois de suite : les deux doivent
réussir, et `git ls-remote` du dépôt de test doit rendre `SEED_SHA` après chacune.

## 7. Sous-lot D — SaaS

Dépend de A. Livrable testable seul jusqu'à `tofu validate` et l'essai à blanc ; le
déploiement réel attend les lots applicatifs (plan directeur §6.7).

### 7.1 `infra/envs/staging/`

`backend "pg" { schema_name = "staging" }`. Variables en plus de celles du §5.1 :

| Variable | Défaut |
|---|---|
| `gateway_image`, `web_image` | aucun |
| `ghcr_pull_username`, `ghcr_pull_token` | aucun |
| `clerk_secret_key`, `clerk_publishable_key` | aucun |
| `github_app` (objet secret : `id`, `private_key`, `webhook_secret`, `client_id`, `client_secret`) | aucun |
| `web_domain`, `gateway_domain` | `staging.gitfacet.com`, `git-staging.gitfacet.com` |
| `secrets_version` | `"1"` |
| `e2e_tenants` | `tenant-a` et `tenant-b` : organisation `e2e-tenant-a`/`e2e-tenant-b`, compte `e2e-a@gitfacet.test`/`e2e-b@gitfacet.test` |

`main.tf` :

```hcl
resource "railway_project" "saas" {
  name                     = "gitfacet-saas"
  workspace_id             = var.workspace_id
  default_environment_name = "staging"
  lifecycle { prevent_destroy = true }
}

module "clerk" {
  source                   = "../../modules/clerk"
  env_name                 = "staging"
  gateway_public_url       = "https://${var.gateway_domain}"
  manage_instance_settings = true
  jwt_template_name        = "git-acl-staging"
  e2e_tenants              = var.e2e_tenants
}

module "railway" {
  source             = "../../modules/railway"
  providers          = { railway = railway, railwayc = railwayc }
  environment_id     = railway_project.saas.default_environment_id
  gateway_image      = var.gateway_image
  web_image          = var.web_image
  ghcr_pull_username = var.ghcr_pull_username
  ghcr_pull_token    = var.ghcr_pull_token
  web_domain         = var.web_domain
  gateway_domain     = var.gateway_domain
  secrets_version    = var.secrets_version
  gateway_variables = {
    IDENTITY_PROVIDER  = "oidc"
    OIDC_ISSUER        = var.oidc_issuer
    OIDC_CLI_CLIENT_ID = module.clerk.gfct_client_id
    OIDC_AUDIENCES     = "https://${var.gateway_domain}"
    PUBLIC_URL         = "https://${var.gateway_domain}"
  }
  web_variables = {
    NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY = var.clerk_publishable_key
    NEXT_PUBLIC_CLERK_SIGN_IN_URL     = "/sign-in"
    NEXT_PUBLIC_CLERK_SIGN_UP_URL     = "/sign-up"
    CLERK_GIT_JWT_TEMPLATE            = "git-acl-staging"
    GITACL_PUBLIC_URL                 = "https://${var.gateway_domain}"
  }
  web_secret_variables = {
    CLERK_SECRET_KEY          = var.clerk_secret_key
    GITHUB_APP_ID             = var.github_app.id
    GITHUB_APP_PRIVATE_KEY    = var.github_app.private_key
    GITHUB_APP_WEBHOOK_SECRET = var.github_app.webhook_secret
    GITHUB_APP_CLIENT_ID      = var.github_app.client_id
    GITHUB_APP_CLIENT_SECRET  = var.github_app.client_secret
  }
}

module "dns" {
  source    = "../../modules/dns"
  providers = { restapi.godaddy = restapi.godaddy }
  zone      = var.zone
  records   = module.railway.dns_records
}

module "github" {
  count       = var.manage_github ? 1 : 0
  source      = "../../modules/github"
  repository  = var.github_repository
  environment = "staging"
  environment_variables = {
    WEB_URL        = "https://${var.web_domain}"
    GATEWAY_URL    = "https://${var.gateway_domain}"
    OIDC_ISSUER    = var.oidc_issuer
    GFCT_CLIENT_ID = module.clerk.gfct_client_id
  }
}
```

`outputs.tf` : `project_id`, `environment_id`, `deployed_images`, `service_ids`,
`gfct_client_id`, `e2e_org_ids`, `e2e_user_ids`, `dns_records`.

### 7.2 `infra/envs/prod/`

`backend "pg" { schema_name = "prod" }`. Différences avec `staging` :

- Lit le projet dans l'état de préproduction :

  ```hcl
  data "terraform_remote_state" "staging" {
    backend = "pg"
    config  = { schema_name = "staging" }
  }

  resource "railway_environment" "production" {
    project_id = data.terraform_remote_state.staging.outputs.project_id
    name       = "production"
    lifecycle { prevent_destroy = true }
  }
  ```

  L'adresse de la base vient de `PG_CONN_STR`, comme pour le reste.
- `web_domain = "gitfacet.com"`, `gateway_domain = "git.gitfacet.com"`,
  `oidc_issuer = "https://clerk.gitfacet.com"`, `jwt_template_name = "git-acl"`, `e2e_tenants = {}`.
- Variable `clerk_dns_records` (même forme que `records` du module `dns`, défaut vide), fusionnée
  avec `module.railway.dns_records`.
- Module `github` : `environment = "production"`, `reviewer_user_ids = var.reviewer_user_ids`,
  `manage_main_ruleset = false` (la règle est posée par `oss-demo`).
- Ressource `github_repository_environment.plan` : environnement `production-plan`, sans
  validation (plan directeur §7.1).

Tant que la décision D1 n'est pas prise, `tofu validate` passe et `tofu plan` échoue sur la
validation du module `dns` : c'est le comportement attendu, à ne pas contourner.

### 7.3 `infra/docker/web.Dockerfile`

Contexte de construction : la racine du dépôt. Deux étapes, base `node:22-bookworm-slim` :

1. Construction : `npm ci` puis `npm run build` dans `web/`. Arguments de construction
   `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `NEXT_PUBLIC_CLERK_SIGN_IN_URL`,
   `NEXT_PUBLIC_CLERK_SIGN_UP_URL` (aucun n'est secret).
2. Exécution : `postgresql-client`, le résultat de la construction, `web/db/migrations` copié
   en `/app/db/migrations`, `infra/scripts/migrate.sh` copié en `/app/migrate.sh`, utilisateur
   non privilégié, `CMD` = démarrage de Next.js sur `$PORT` et `$HOSTNAME`.

Étiquette `org.opencontainers.image.source=https://github.com/eltonio450/git-acl` : elle
rattache le paquet au dépôt, ce qui le garde privé et donne au jeton du workflow le droit de
le pousser.

### 7.4 `infra/scripts/migrate.sh`

Entrées : `DATABASE_URL`, `MIGRATIONS_DIR` (défaut `/app/db/migrations`). Avec `psql` et
`ON_ERROR_STOP=1` :

1. `pg_advisory_lock` sur une constante fixe, pour la durée de la session.
2. `create table if not exists schema_migrations (version text primary key, applied_at timestamptz not null default now())`.
3. Pour chaque `*.sql` dans l'ordre des noms, s'il n'est pas noté : l'exécuter et l'inscrire
   dans la **même** transaction.
4. Affiche les fichiers appliqués ; code non nul à la première erreur.

Deux exécutions simultanées ne doivent appliquer chaque fichier qu'une fois.

### 7.5 `cd-saas.yml`

Graphe des travaux et rôle de chacun : plan directeur §7.2. Détails :

- Premier travail `gate` : sortie `enabled` = `vars.SAAS_CD_ENABLED == 'true'` ; tous les autres
  en dépendent.
- Étiquettes d'images : `ghcr.io/eltonio450/gitfacet-gateway-saas:<sha>`,
  `ghcr.io/eltonio450/gitfacet-web:<sha>-staging`, `…:<sha>-production`.
- Chemin du Dockerfile de la passerelle : variable de dépôt `GATEWAY_SAAS_DOCKERFILE` ; absente
  ou fichier introuvable → échec du travail `build` avec un message qui renvoie au §6.7.
- Preuve « image privée » : demander un jeton anonyme à
  `https://ghcr.io/token?scope=repository:eltonio450/<nom>:pull`, puis `GET` du manifeste par
  son empreinte ; toute réponse 200 fait échouer le travail.
- Chaque travail qui lance `tofu` : installation d'OpenTofu à la version de
  `infra/versions.tofu.env`, `create-tfstate-db.sh` (mode `ensure` pour les déploiements),
  `source infra/scripts/tofu-env.sh`, `tofu -chdir=infra/envs/<racine> init -input=false`.
- Empreintes précédentes : `tofu output -json deployed_images` **avant** l'application,
  passées aux travaux de retour arrière par les sorties du travail. Au tout premier
  déploiement il n'y en a pas : le retour arrière est alors sauté, avec une annonce.
- Application : `tofu apply -auto-approve -lock-timeout=10m -var gateway_image=… -var web_image=…`.
- Travaux de production : `environment: production` ; préproduction : `environment: staging`.
- Lancement manuel : entrées `gateway_image`, `web_image_staging`, `web_image_production`
  (références complètes avec empreinte) et `target` (`staging` ou `production`) ; saute `build`.

### 7.6 `tests/e2e/run-saas-tenants.sh` et `clerk-mint-git-token.sh`

Spécification : plan directeur §7.2. Entrées : `GATEWAY_URL`, `CLERK_SECRET_KEY` (instance de
test), `CD_E2E_GITHUB_TOKEN`, et la sortie JSON `e2e_org_ids`/`e2e_user_ids` de la racine
`staging`. Le script réutilise `tests/e2e/live/seed.sh` (avec un marqueur par locataire) et les
fonctions de verrou et de remise à zéro, à extraire dans `tests/e2e/live/lib.sh`.

`clerk-mint-git-token.sh <user_id> <modèle>` : `POST /v1/sessions` (`user_id`), puis
`POST /v1/sessions/{id}/tokens/{modèle}` ; affiche le jeton sur la sortie standard, rien d'autre.
Refuse de tourner si la clé ne commence pas par `sk_test_`.

Point à confirmer à la première exécution : qu'une session créée par l'API porte bien une
organisation active, donc que le jeton contient `org_id`. Sinon, le locataire se déduit de
l'adresse du dépôt et de l'adhésion vérifiée par l'interface interne du site ; c'est au lot
passerelle de trancher, le test ne change pas.

### 7.7 Validation du sous-lot D

Commandes 1 à 7 du §10. Le premier déploiement réel exige, dans l'ordre : `GHCR_PULL_TOKEN`,
App GitHub de préproduction créée (sous-lot E), lots applicatifs livrés, puis
`SAAS_CD_ENABLED=true`.

## 8. Sous-lot E — contrôles, App GitHub, garde-fous

### 8.1 `infra-ci.yml`

Spécification : plan directeur §7.1. Détails :

- `plan` : `needs: [static]`, matrice `root: [oss-demo, staging, prod]`, `fail-fast: false`,
  `environment` = `production-plan` pour `prod`, aucun pour les autres.
- Images à planifier : `tofu output -json deployed_images` ; si vide,
  `ghcr.io/eltonio450/gitfacet-<nom>:bootstrap`.
- Commentaire de demande de fusion : un par racine, mis à jour d'une exécution à l'autre
  (marqueur caché dans le texte), contenant le seul résumé (`tofu show -no-color plan.bin`,
  tronqué à 60 000 caractères). Les valeurs secrètes y sont déjà masquées par OpenTofu.
- Sur `main` : les mêmes travaux, sans commentaire. Aucune application : l'application de
  `oss-demo` se fait par lancement manuel de `infra-ci` avec l'entrée `apply: oss-demo`, celle
  de `staging` et `prod` par `cd-saas`.

### 8.2 `infra/github-app/create-app.sh <staging|production>`

Spécification : plan directeur §8. Détails :

- Exige `gh` connecté avec le droit d'écrire les secrets d'environnement du dépôt, `jq`,
  `python3`.
- Variante préproduction calculée par `jq` depuis `manifest.json` : nom `GitFacet Staging`,
  remplacement de `https://gitfacet.com` par `https://staging.gitfacet.com` dans `url`,
  `hook_attributes.url`, `callback_urls[]`, `setup_url` ; `public: false`.
- Serveur local sur `127.0.0.1:8765`, arrêté après un seul retour ou 10 minutes.
- `state` aléatoire, comparé au retour ; différence → abandon sans échange.
- La réponse de l'échange n'est jamais écrite sur disque ni affichée ; chaque valeur part dans
  `gh secret set <NOM> --env <environnement> --repo eltonio450/git-acl` par l'entrée standard.
- Fin : affiche l'identifiant numérique, le nom court de l'App et l'adresse
  `https://github.com/apps/<nom court>/installations/new`.
- Option `--dry-run` : affiche le manifeste qui serait envoyé, et s'arrête.

### 8.3 `tests/ci/verify-dist-and-workflows.sh`

Ajouter les six règles du §9 du plan directeur, dans la section 2 existante (même style Python
ou `yq` que les règles en place), et étendre la section 1 :

- `shellcheck` et `bash -n` sur `infra/**/*.sh`, `tests/e2e/run-cd-live-github.sh`,
  `tests/e2e/smoke-deployed.sh`, `tests/e2e/run-saas-tenants.sh`, `tests/e2e/live/*.sh`.
- La liste des workflows obligatoires gagne `cd-e2e-live.yml`, `infra-ci.yml`, `cd-saas.yml`.

La règle 5 (réglages de `oss-demo` égaux à `dist/railway/railway.toml`) compare les quatre
valeurs lues par expression régulière dans les deux fichiers ; pas d'analyseur HCL à installer.

### 8.4 `ci.yml`

Aucun travail existant ne change. Le travail `dist-docker-build` lance déjà
`verify-dist-and-workflows.sh` : les règles nouvelles y tournent donc sans ajout. Seul ajout :
une étape `python3 -m py_compile tests/e2e/oidc/mock-idp.py infra/tests/mock-apis.py` dans ce
même travail.

## 9. Essai à blanc (`infra/tests/dry-run.sh`)

But : exécuter pour de vrai les scripts et le module `dns` contre de faux services locaux,
sans aucun secret ni accès aux vrais comptes. Dépendances : `python3`, `jq`, `curl`, `tofu`,
et Docker pour l'étape 7 (sautée avec une annonce si `DRY_RUN_SKIP_DOCKER=1`).

`infra/tests/mock-apis.py serve <dossier> <fichier prêt>` (bibliothèque standard seulement)
démarre trois serveurs HTTP sur des ports libres de `127.0.0.1`, écrit leurs adresses dans le
fichier prêt et tient un journal de chaque appel reçu (`calls.jsonl`) :

| Faux service | Comportement |
|---|---|
| Railway | `POST /graphql/v2`. Mémoire : projets, environnements, services, variables, volumes, accès réseau. Répond aux requêtes et mutations utilisées par `create-tfstate-db.sh`, `railway-ids.sh` et `railway-domain-status.sh`. Toute autre opération : `errors`. En-tête `Authorization` exigé. |
| GoDaddy v3 | `GET`/`POST /zones/{zone}/dns-records`, `PUT`/`DELETE …/{recordId}`. Applique les règles réelles : filtres `type` et `name`, pagination, `ttl` hors de 600–86 400 → 422, CNAME sur `@` → 422, doublon nom+type pour un CNAME → 409, `recordId` inconnu → 404. Pas de lecture par identifiant (404), comme l'API réelle. |
| Clerk | `GET`/`PATCH /v1/oauth_applications/{id}`. Un mode `MOCK_CLERK_IGNORE_PKCE=1` ignore `pkce_required`, pour vérifier que le script le détecte. |

`infra/tests/dns-fixture/main.tf` : une racine minimale à état local, qui branche `restapi`
sur le faux GoDaddy (`uri` reçu en variable) et appelle `modules/dns` avec les enregistrements
reçus en variable.

Étapes de `dry-run.sh`, chacune affichée `OK` ou `ÉCHEC` :

1. `create-tfstate-db.sh --print-only` sur un faux Railway vide : code 3.
2. `create-tfstate-db.sh --print` (avec `TFSTATE_SKIP_WAIT=1`) : crée projet, service, volume,
   accès réseau ; l'adresse rendue a la forme attendue.
3. Seconde exécution : aucune mutation dans le journal, adresse identique.
4. `railway-ids.sh gitfacet-tfstate production postgres` : trois identifiants ; nom inconnu : code 4.
5. `clerk-oauth-app-ensure.sh` : un `PATCH` la première fois, aucun la seconde ; avec
   `MOCK_CLERK_IGNORE_PKCE=1` : code 1.
6. Module `dns` : `tofu apply` crée deux enregistrements (un CNAME, un TXT) ;
   `tofu plan -detailed-exitcode` rend 0 ; changer une valeur produit un `PUT` ;
   `tofu destroy` produit deux `DELETE` ; un CNAME sur `@` et un `ttl` de 300 font échouer le
   plan **avant** tout appel (journal vide). `godaddy-dns-audit.sh` signale un enregistrement
   `A` préexistant sur `@` (code 2).
7. `migrate.sh` contre un `postgres:17` jetable : deux exécutions simultanées, chaque fichier
   appliqué une fois ; une migration fautive laisse la table `schema_migrations` sans sa ligne.

Hors de portée de l'essai à blanc : les fournisseurs Railway et Clerk eux-mêmes, dont
l'adresse de service n'est pas réglable. Ils sont couverts par `tofu validate` puis par le
plan réel sur demande de fusion.

## 10. Commandes de validation

À lancer depuis la racine du dépôt. Toutes doivent sortir en code 0.

```bash
# 1. Mise en forme
tofu fmt -check -recursive infra

# 2. Validité de chaque racine et de la racine d'essai (sans état distant, sans secret)
for r in infra/envs/oss-demo infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
  tofu -chdir="$r" init -backend=false -input=false >/dev/null && tofu -chdir="$r" validate
done

# 3. Scripts shell
shellcheck infra/bootstrap/*.sh infra/scripts/*.sh infra/github-app/*.sh infra/tests/*.sh \
  tests/e2e/run-cd-live-github.sh tests/e2e/smoke-deployed.sh tests/e2e/run-saas-tenants.sh \
  tests/e2e/live/*.sh

# 4. Workflows
actionlint .github/workflows/*.yml

# 5. Garde-fous du dépôt (règles anciennes et nouvelles)
bash tests/ci/verify-dist-and-workflows.sh

# 6. Non-régression du banc existant, après modification du faux fournisseur et de gfct
python3 -m py_compile tests/e2e/oidc/mock-idp.py infra/tests/mock-apis.py
cargo fmt --manifest-path cli/Cargo.toml -- --check
cargo test --manifest-path cli/Cargo.toml
bash tests/e2e/run-oidc-e2e.sh

# 7. Essai à blanc et analyse de configuration
bash infra/tests/dry-run.sh
trivy config --exit-code 1 --severity HIGH,CRITICAL infra
jq -e '.default_events == [] and .public == true
       and .default_permissions == {"contents":"write","metadata":"read"}' \
  infra/github-app/manifest.json
bash infra/github-app/create-app.sh staging --dry-run | jq -e '.name == "GitFacet Staging" and .public == false'

# 8. Test en direct, sur un poste, avec le jeton du dépôt de test dans l'environnement
./dist/assemble.sh /tmp/git-acl-dist-live
docker build -t git-acl-release:live /tmp/git-acl-dist-live
bash tests/e2e/run-cd-live-github.sh
bash tests/e2e/run-cd-live-github.sh --reset-only
```

La commande 8 est la seule qui touche un vrai service (le dépôt `gitfacet/git-acl-cd-e2e`).

## 11. Définition de « terminé »

| Sous-lot | Terminé quand |
|---|---|
| A | Commandes 1 à 4 et 7 vertes ; `infra/README.md` décrit l'amorçage, la correspondance des secrets et la reprise d'un enregistrement DNS existant |
| B | Commandes 1 à 7 vertes ; après fusion, deux déploiements automatiques de la démo réussis sur `https://demo.gitfacet.com`, vérification comprise |
| C | Commandes 3 à 6 et 8 vertes ; deux exécutions manuelles successives de `cd-e2e-live` vertes ; `git ls-remote` du dépôt de test rend `SEED_SHA` après chacune ; un échec volontaire d'un scénario empêche `cd-railway` de démarrer |
| D | Commandes 1 à 7 vertes ; `cd-saas` avec `SAAS_CD_ENABLED` absent se termine en succès sans rien construire |
| E | Commandes 4, 5 et 7 vertes ; un plan apparaît en commentaire d'une demande de fusion qui touche `infra/` ; une demande venant d'une copie externe ne lance pas `plan` |

Preuve attendue dans chaque demande de fusion : la sortie des commandes concernées, et le lien
vers l'exécution des workflows.

## 12. Ce qui n'est pas dans ce lot

1. Les décisions D1 à D5 et la création des jetons : elles reviennent à Antoine (plan directeur §1).
2. La passerelle à plusieurs dépôts, le remplacement du pilote de base de données du site, les
   routes de l'App GitHub : lots applicatifs (plan directeur §6.7).
3. La variante Cloudflare du module `dns`, si D1 la retient : même interface (`zone`,
   `records`), fournisseur `cloudflare/cloudflare`, à spécifier à ce moment-là.
4. La suppression de l'ancien projet `gitfacet-demo` : faite à la main par Antoine, après la
   liste de contrôle du §4.4 du plan directeur.
