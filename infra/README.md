# `infra/` — infrastructure déclarative de GitFacet

OpenTofu décrit tout ce qui tourne hors du code : projets Railway, DNS GoDaddy, client OAuth
Clerk, environnements et règles GitHub. Rien ne s'applique depuis un poste : les créations
réelles passent par les workflows `infra-ci.yml` (démo) et `cd-saas.yml` (SaaS).

Conception : [`docs/design/infra-iac-cicd-blueprint.md`](../docs/design/infra-iac-cicd-blueprint.md)
(plan directeur), [`docs/design/opus-infra-package.md`](../docs/design/opus-infra-package.md)
(cahier des charges) et [`docs/design/wave2-reconciliation.md`](../docs/design/wave2-reconciliation.md)
(arbitrages, fait foi en cas de divergence).

Vocabulaire : une **racine** est un dossier `envs/<nom>/` appliqué d'un bloc avec son propre
**état** (le registre de ce qu'OpenTofu a créé) ; une **empreinte** est l'identifiant
`sha256:…` d'une image Docker.

## 1. Contenu

| Chemin | Rôle |
|---|---|
| `versions.tofu.env` | Versions d'OpenTofu et de Trivy (analyse de configuration) lues par les workflows |
| `bootstrap/create-tfstate-db.sh` | Crée si besoin la base Postgres qui garde l'état, et rend son adresse |
| `modules/railway` | Site, passerelle, Postgres et cache du SaaS dans un environnement Railway |
| `modules/dns` | Enregistrements DNS par l'API GoDaddy v3 |
| `modules/clerk` | Client OAuth de la CLI `gfct`, modèle de jeton Git, organisations de test |
| `modules/github` | Environnement GitHub Actions, ses variables et secrets, règle sur `main` |
| `envs/oss-demo` | Démo open source `gitfacet-oss-demo` (`demo.gitfacet.com`) |
| `envs/site` | Landing statique Astro (`site/`), projet `gitfacet-site`, service `landing` (`www.gitfacet.com`) |
| `envs/staging`, `envs/prod` | SaaS `gitfacet-saas`, préproduction et production |
| `scripts/` | Appels Railway, Clerk et GoDaddy que les fournisseurs ne savent pas faire |
| `github-app/` | Manifeste de l'App GitHub (verrouillé) et script de création |
| `tests/` | Faux services et essai à blanc (`dry-run.sh`) |

L'image du site et ses migrations Postgres appartiennent au lot web : `web/Dockerfile` et
`web/db/migrate.mjs`. Le module `railway` lance ces migrations comme commande avant
déploiement du service web (variable `web_migrate_command`, défaut `node db/migrate.mjs`).

## 2. Amorçage de la base d'état `gitfacet-tfstate`

L'état de chaque racine est un schéma de la base `tfstate` du projet Railway
`gitfacet-tfstate` (espace de travail « Git Facet ») : `oss_demo`, `staging`, `prod`. Aucun
secret supplémentaire : l'adresse se déduit du jeton Railway.

```bash
export RAILWAY_API_TOKEN=…            # jeton d'espace de travail
bash infra/bootstrap/create-tfstate-db.sh            # crée ce qui manque (idempotent)
bash infra/bootstrap/create-tfstate-db.sh --print-only --print   # adresse, sans rien créer
```

- Deux exécutions successives donnent la même adresse ; la seconde n'envoie aucune mutation.
- `--print-only` sort en code 3 si la base n'existe pas encore.
- Sous GitHub Actions, le script masque le mot de passe et écrit `PG_CONN_STR` dans
  `$GITHUB_ENV` sans rien afficher ; ailleurs il n'affiche l'adresse qu'avec `--print`.
- Image Postgres utilisée : `ghcr.io/railwayapp-templates/postgres-ssl:17` (variable
  `TFSTATE_POSTGRES_IMAGE`). À confirmer à la première exécution ; si elle a changé, prendre
  celle du modèle Postgres officiel de Railway et corriger cette ligne.
- Sauvegardes du volume : à activer une fois à la main dans Railway.

## 3. Correspondance des secrets

`scripts/tofu-env.sh`, inclus par `source` avant chaque `tofu`, traduit les secrets GitHub :

| Secret ou variable GitHub | Devient |
|---|---|
| `RAILWAY_API_TOKEN` | `TF_VAR_railway_token` (les deux fournisseurs Railway) ; `PG_CONN_STR` par l'amorçage |
| `CLERK_SECRET_KEY` | `CLERK_API_KEY` (fournisseur Clerk) et `TF_VAR_clerk_secret_key` |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` | `TF_VAR_clerk_publishable_key` |
| `GODADDY_API_TOKEN` | `TF_VAR_godaddy_api_token` |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (fournisseur GitHub) ; absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
| `GITHUB_APP_ID`, `…_PRIVATE_KEY`, `…_WEBHOOK_SECRET`, `…_CLIENT_ID`, `…_CLIENT_SECRET` (secrets d'environnement) | `TF_VAR_github_app` (objet JSON) |

Variables de dépôt lues par les workflows : `SAAS_CD_ENABLED` (interrupteur de `cd-saas`),
`GATEWAY_SAAS_DOCKERFILE` (Dockerfile de la passerelle SaaS), `DEMO_GITHUB_REPO` (dépôt servi
par la démo, décision D5), `DEMO_OIDC_ORG_ID` ou `DEMO_ORG_DOMAIN` (restriction d'organisation
de la démo, obligatoire depuis le durcissement SEC-02).

Le jeton Railway n'est jamais exporté sous le nom `RAILWAY_TOKEN` : la CLI Railway lirait ce
nom comme un jeton de projet.

## 4. Reprendre un enregistrement DNS existant

Un enregistrement déjà présent sur un nom géré (`@`, `www`, `git`, `staging`, `git-staging`,
`demo`, `clerk`, `accounts`) fait échouer la création. Avant la première application :

```bash
GODADDY_API_TOKEN=… bash infra/scripts/godaddy-dns-audit.sh gitfacet.com
```

Code 2 s'il trouve un conflit, avec la commande à copier. Pour reprendre l'enregistrement
plutôt que le supprimer (clé = clé de la table `records`, par exemple `gateway-route`) :

```bash
tofu -chdir=infra/envs/<racine> import \
  'module.dns.restapi_object.record["<clé>"]' /zones/gitfacet.com/dns-records/<recordId>
```

GoDaddy refuse un CNAME sur `@` (racine de la zone). Décision D1, découpage des domaines :

| Domaine | Contenu | Racine OpenTofu |
|---|---|---|
| `www.gitfacet.com` | Landing statique Astro (`site/`), déployée par `cd-site.yml` | `envs/site` |
| `gitfacet.com` | Redirection vers `https://www.gitfacet.com`, réglée dans l'interface GoDaddy (le jeton n'a pas le droit `domains.forward:update`) | aucune |
| `app.gitfacet.com` | Application web Next.js (`web/`), variable `web_domain` | `envs/prod` |
| `git.gitfacet.com` | Passerelle SaaS, variable `gateway_domain` | `envs/prod` |
| `demo.gitfacet.com` | Démo open source | `envs/oss-demo` |

La validation « pas de CNAME sur `@` » du module `dns` reste en place comme garde-fou.
`scripts/railway-domain-status.sh` affiche le type d'enregistrement que Railway attend
réellement et l'état du certificat.

## 5. Migration depuis `gitfacet-demo`

La démo quitte l'ancien projet personnel `gitfacet-demo` pour `gitfacet-oss-demo`, décrit par
`envs/oss-demo` :

1. Lancer `infra-ci` à la main sur `main` avec l'entrée `apply: oss-demo` : projet, service
   vide, client OAuth, domaine et DNS sont créés ; l'ancienne démo n'est pas touchée.
2. Poser `GITHUB_TOKEN` à la main sur le nouveau service (il est dans `preserve_variables`),
   et renseigner `DEMO_GITHUB_REPO` et `DEMO_OIDC_ORG_ID` ou `DEMO_ORG_DOMAIN`.
3. Fusionner le passage de `cd-railway.yml` sur `infra/scripts/railway-ids.sh` (lot sécurité) :
   le déploiement suivant vise le nouveau projet.
4. Après recette et deux déploiements réussis, dérouler la liste de suppression du §4.4 du
   plan directeur (anciens secrets `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`,
   `RAILWAY_ENVIRONMENT_ID`, ancien client Clerk, ancien projet).

## 6. Contrôles locaux

```bash
tofu fmt -check -recursive infra
for r in infra/envs/oss-demo infra/envs/site infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
  tofu -chdir="$r" init -backend=false -input=false && tofu -chdir="$r" validate
done
bash infra/tests/dry-run.sh          # faux Railway, GoDaddy et Clerk ; aucun secret
trivy config --exit-code 1 --severity HIGH,CRITICAL infra
bash infra/github-app/create-app.sh staging --dry-run
```

Les fichiers de verrouillage `.terraform.lock.hcl` se régénèrent par
`tofu providers lock -platform=linux_amd64 -platform=darwin_arm64` dans chaque racine.
