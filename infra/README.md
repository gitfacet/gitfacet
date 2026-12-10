# `infra/` — infrastructure déclarative de GitFacet

OpenTofu décrit tout ce qui tourne hors du code : projets Railway, DNS Cloudflare, client OAuth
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
| `modules/dns` | DNS records in the Cloudflare zone (`cloudflare/cloudflare` v5), DNS only unless `proxied = true` |
| `modules/site-edge` | Cloudflare edge of the landing page: 301 from `www` to the apex (Single Redirect rule) and zone TLS settings |
| `modules/clerk` | Client OAuth de la CLI `gfct`, modèle de jeton Git, organisations de test |
| `modules/github` | Environnement GitHub Actions, ses variables et secrets, règle sur `main` |
| `envs/oss-demo` | Démo open source `gitfacet-oss-demo` (`demo.gitfacet.com`) |
| `envs/site` | Static Astro landing page (`site/`) on Cloudflare Pages, project `gitfacet-site` (`https://gitfacet.com`, `www` redirected) |
| `envs/staging`, `envs/prod` | SaaS `gitfacet-saas`, préproduction et production |
| `scripts/` | Appels Railway et Clerk que les fournisseurs ne savent pas faire |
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
| `CLOUDFLARE_API_TOKEN` (secret) | `TF_VAR_cloudflare_api_token` (Cloudflare provider; token scoped to the `gitfacet.com` zone) |
| `CLOUDFLARE_ZONE_ID` (repository variable) | `TF_VAR_cloudflare_zone_id` |
| `CLOUDFLARE_ACCOUNT_ID` (repository variable) | `TF_VAR_cloudflare_account_id` (account that owns the Pages project of `envs/site`) |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (fournisseur GitHub) ; absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
| `GITHUB_APP_ID`, `…_PRIVATE_KEY`, `…_WEBHOOK_SECRET`, `…_CLIENT_ID`, `…_CLIENT_SECRET` (secrets d'environnement) | `TF_VAR_github_app` (objet JSON) |

Variables de dépôt lues par les workflows : `SAAS_CD_ENABLED` (interrupteur de `cd-saas`),
`GATEWAY_SAAS_DOCKERFILE` (Dockerfile de la passerelle SaaS), `DEMO_GITHUB_REPO` (dépôt servi
par la démo, décision D5), `DEMO_OIDC_ORG_ID` ou `DEMO_ORG_DOMAIN` (restriction d'organisation
de la démo, obligatoire depuis le durcissement SEC-02).

Le jeton Railway n'est jamais exporté sous le nom `RAILWAY_TOKEN` : la CLI Railway lirait ce
nom comme un jeton de projet.

## 4. DNS on Cloudflare

The `gitfacet.com` zone is hosted by Cloudflare (Free plan); every record is described in
OpenTofu. The API token has rights on this zone (zone read, DNS, zone settings, SSL, dynamic
redirects) and on Cloudflare Pages of the account (`Account > Cloudflare Pages > Edit`, used by
`envs/site` and by `wrangler pages deploy` in `cd-site.yml`).

| Domain | Content | Cloudflare record | OpenTofu root |
|---|---|---|---|
| `gitfacet.com` | Canonical address of the static Astro landing page (`site/`) on Cloudflare Pages, deployed by `cd-site.yml` | CNAME on `@` to `gitfacet-site.pages.dev` (CNAME flattening), proxied | `envs/site` |
| `www.gitfacet.com` | 301 to `https://gitfacet.com`, path and query string kept | `AAAA 100::` placeholder, proxied, plus a Single Redirect rule | `envs/site` (`modules/site-edge`) |
| `app.gitfacet.com` | Next.js web application (`web/`), variable `web_domain` | CNAME, DNS only | `envs/prod` |
| `git.gitfacet.com` | SaaS gateway, variable `gateway_domain` | CNAME, DNS only | `envs/prod` |
| `demo.gitfacet.com` | Open source demo | CNAME, DNS only | `envs/oss-demo` |
| `staging.gitfacet.com`, `git-staging.gitfacet.com` | Pre-production | CNAME, DNS only | `envs/staging` |

- **CNAME flattening.** Cloudflare accepts a CNAME on the zone apex `@` and answers it with the
  target's addresses, so the apex can point at another name like any subdomain.
- **DNS only (`proxied = false`) by default.** Railway then sees the real requests, issues and
  renews the TLS certificate itself (ACME), and `git push` / `git clone` on `git.*` and `demo.*`
  avoid the 100 MB request body limit of the Cloudflare Free proxy. Clerk records must stay
  DNS only as well.
- **The landing page apex is proxied.** Cloudflare Pages serves it behind the Cloudflare edge,
  with the edge certificate already issued for `gitfacet.com` and `*.gitfacet.com`; no Railway
  ownership check is involved any more.
- **`www` only exists for the redirect.** Its `AAAA 100::` record (a discard address, never
  reached) is proxied so that Cloudflare receives the requests and answers the 301 itself.
- **Zone settings** (`modules/site-edge`): SSL mode `strict` (Cloudflare checks the origin
  certificate), always use HTTPS, TLS 1.2 minimum. They cannot be "destroyed": removing them
  from the code only stops managing them.
- **Validations of `modules/dns`:** `proxied = true` is refused on any type other than A, AAAA
  and CNAME (TXT included); `ttl` is `1` (automatic) or between 60 and 86 400 seconds; a proxied
  record always gets `ttl = 1`. Names are sent fully qualified and TXT values without
  surrounding quotes, as the API returns them, so that plans stay empty.
- `scripts/railway-domain-status.sh` shows the record Railway actually expects and the state of
  its certificate (Railway roots only).

An existing record on a managed name makes the creation fail. To take it over rather than
delete it (key = key of the `records` table, e.g. `gateway-route`; record identifier from the
Cloudflare dashboard or API):

```bash
tofu -chdir=infra/envs/<root> import \
  'module.dns.cloudflare_dns_record.record["<key>"]' '<zone_id>/<record_id>'
```

### Migration from GoDaddy

The four roots used to manage their records through the GoDaddy v3 API (`Mastercard/restapi`).
`oss-demo`, `staging` and `prod` still have a
`removed { from = module.dns.restapi_object.record, destroy = false }` block: the next plan
"forgets" those records (`N to forget`) without any call to GoDaddy and without GoDaddy token,
and creates their Cloudflare equivalents. OpenTofu 1.13 still needs a `restapi` provider
configuration to read such a state, so each of these roots keeps a token-less stub pointing at
a closed local port (`http://127.0.0.1:9`): refreshing the forgotten records fails locally and
is ignored. Once a root's state is migrated, delete its `removed` block, its `restapi` stub and
its lock file entry. `envs/site` is already migrated (run 48549011093) and no longer has them.

### Landing page: from Railway to Cloudflare Pages

`envs/site` used to run the landing page as a Railway service (`gitfacet-site` project, `landing`
service, custom domain `gitfacet.com`). Railway never validated the apex behind Cloudflare's
CNAME flattening, so the landing page now lives on Cloudflare Pages (free plan). Migration, in
this order:

1. Set the repository variable `CLOUDFLARE_ACCOUNT_ID` and give the `CLOUDFLARE_API_TOKEN`
   token the `Account > Cloudflare Pages > Edit` permission.
2. Run `infra-ci` by hand on `main` with `apply: site`. The apply creates the Pages project
   `gitfacet-site` and its custom domain `gitfacet.com`, moves the apex CNAME to
   `gitfacet-site.pages.dev` (proxied), deletes the `_railway-verify` TXT record, destroys the
   Railway `landing` service and custom domain, and only forgets the Railway project
   (`removed { destroy = false }`). The apex answers an error until step 3.
3. Run `cd-site` (`workflow_dispatch`): it builds `site/dist`, uploads it with
   `wrangler pages deploy` and checks it with `tests/e2e/smoke-site.sh`.
4. Delete the empty Railway project `gitfacet-site` by hand. Then remove the `removed` block,
   the `railway` and `railwayc` providers of `envs/site`, the `railway_token` variable and their
   lock file entries.

Step 11 of `tests/dry-run.sh` proves step 2 on the real `envs/site` root: the state of
the Railway era (Cloudflare records and edge applied for real against the fake Cloudflare, plus
the three Railway resources) is planned and applied without any outgoing request. Railway
destructions are only planned: `terraform-community-providers/railway` always calls the real
Railway API, which the dry run blocks.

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
bash infra/tests/dry-run.sh          # fake Railway, Cloudflare (DNS, Pages) and Clerk; no secret
trivy config --exit-code 1 --severity HIGH,CRITICAL infra
bash infra/github-app/create-app.sh staging --dry-run
```

Les fichiers de verrouillage `.terraform.lock.hcl` se régénèrent par
`tofu providers lock -platform=linux_amd64 -platform=darwin_arm64` dans chaque racine.
