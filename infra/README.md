# `infra/` — Declarative Infrastructure for GitFacet

OpenTofu describes everything running outside application code: Railway projects, Cloudflare DNS,
Clerk OAuth client, GitHub environments and rulesets. Nothing is applied from a developer laptop:
real changes go through the `infra-ci.yml` (demo) and `cd-saas.yml` (SaaS) workflows.

Design docs: [`docs/design/infra-iac-cicd-blueprint.md`](../docs/design/infra-iac-cicd-blueprint.md)
(master blueprint), [`docs/design/opus-infra-package.md`](../docs/design/opus-infra-package.md)
(specification), and [`docs/design/wave2-reconciliation.md`](../docs/design/wave2-reconciliation.md)
(reconciliation decisions — authoritative in case of discrepancy).

Vocabulary: a **root** is a directory `envs/<name>/` applied as a unit with its own **state** (the
registry of what OpenTofu has created); a **digest** is the `sha256:…` identifier of a Docker image.

## 1. Contents

| Path | Role |
|---|---|
| `versions.tofu.env` | OpenTofu and Trivy (config scan) versions read by workflows |
| `bootstrap/create-tfstate-db.sh` | Creates the Postgres state database if needed and outputs its connection string |
| `modules/railway` | SaaS web app, gateway, Postgres, and cache inside a Railway environment |
| `modules/dns` | DNS records in the Cloudflare zone (`cloudflare/cloudflare` v5), DNS only unless `proxied = true` |
| `modules/site-edge` | Cloudflare edge for the landing page: 301 from `www` to the apex (Single Redirect rule) and zone TLS settings |
| `modules/clerk` | OAuth client for the `gfct` CLI, Git JWT template, test organizations |
| `modules/github` | GitHub Actions environment, its variables and secrets, `main` ruleset |
| `envs/oss-demo` | Open-source demo `gitfacet-oss-demo` (`demo.gitfacet.com`) |
| `envs/site` | Static Astro landing page (`site/`) on Cloudflare Pages, project `gitfacet-site` (`https://gitfacet.com`, `www` redirected) |
| `envs/staging`, `envs/prod` | SaaS `gitfacet-saas`, staging and production |
| `scripts/` | Railway and Clerk API calls that providers do not support natively |
| `github-app/` | GitHub App manifest (locked) and creation script |
| `tests/` | Mock services and dry run (`dry-run.sh`) |

The web app image and its Postgres migrations belong to the web package: `web/Dockerfile` and
`web/db/migrate.mjs`. The `railway` module runs these migrations as a pre-deploy command on the
web service (`web_migrate_command` variable, default `node db/migrate.mjs`).

## 2. Bootstrapping the `gitfacet-tfstate` State Database

Each root's state lives in its own schema of the `tfstate` database inside Railway project
`gitfacet-tfstate` ("Git Facet" workspace): `oss_demo`, `staging`, `prod`. No extra secret is
needed: the connection string is derived from the Railway API token.

```bash
export RAILWAY_API_TOKEN=…            # workspace token
bash infra/bootstrap/create-tfstate-db.sh            # creates whatever is missing (idempotent)
bash infra/bootstrap/create-tfstate-db.sh --print-only --print   # connection string, creating nothing
```

- Two consecutive runs return the same connection string; the second sends zero mutations.
- `--print-only` exits with code 3 if the database does not exist yet.
- Under GitHub Actions, the script masks the password and writes `PG_CONN_STR` to `$GITHUB_ENV`
  without printing anything; elsewhere it prints the connection string only with `--print`.
- Postgres image used: `ghcr.io/railwayapp-templates/postgres-ssl:17` (`TFSTATE_POSTGRES_IMAGE`
  variable). Confirm on first run; if it has changed, use Railway's official Postgres template image
  and update this line.
- Volume backups: enable once manually in Railway.

## 3. Secret Mapping

`scripts/tofu-env.sh`, sourced before each `tofu` run, translates GitHub secrets:

| GitHub secret or variable | Becomes |
|---|---|
| `RAILWAY_API_TOKEN` | `TF_VAR_railway_token` (both Railway providers); `PG_CONN_STR` via bootstrap |
| `CLERK_SECRET_KEY` | `CLERK_API_KEY` (Clerk provider) and `TF_VAR_clerk_secret_key` |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` | `TF_VAR_clerk_publishable_key` |
| `CLOUDFLARE_API_TOKEN` (secret) | `TF_VAR_cloudflare_api_token` (Cloudflare provider; token scoped to the `gitfacet.com` zone) |
| `CLOUDFLARE_ZONE_ID` (repository variable) | `TF_VAR_cloudflare_zone_id` |
| `CLOUDFLARE_ACCOUNT_ID` (repository variable) | `TF_VAR_cloudflare_account_id` (account that owns the Pages project of `envs/site`) |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (GitHub provider); absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
| `GITHUB_APP_ID`, `…_PRIVATE_KEY`, `…_WEBHOOK_SECRET`, `…_CLIENT_ID`, `…_CLIENT_SECRET` (environment secrets) | `TF_VAR_github_app` (JSON object) |

Repository variables read by workflows: `SAAS_CD_ENABLED` (`cd-saas` feature switch),
`GATEWAY_SAAS_DOCKERFILE` (SaaS gateway Dockerfile), `DEMO_GITHUB_REPO` (repository served by the
demo, decision D5), `DEMO_OIDC_ORG_ID` or `DEMO_ORG_DOMAIN` (demo organization restriction,
mandatory since SEC-02 hardening).

The Railway token is never exported as `RAILWAY_TOKEN`: the Railway CLI would interpret that name
as a project-scoped token.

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

## 5. Migration from `gitfacet-demo`

The demo moves from the old personal project `gitfacet-demo` to `gitfacet-oss-demo`, described by
`envs/oss-demo`:

1. Trigger `infra-ci` manually on `main` with input `apply: oss-demo`: project, empty service,
   OAuth client, domain, and DNS are created; the old demo is untouched.
2. Set `GITHUB_TOKEN` manually on the new service (it is listed in `preserve_variables`), and set
   `DEMO_GITHUB_REPO` plus `DEMO_OIDC_ORG_ID` or `DEMO_ORG_DOMAIN`.
3. Merge the update switching `cd-railway.yml` onto `infra/scripts/railway-ids.sh` (security
   package): the next deployment targets the new project.
4. After acceptance testing and two successful deployments, work through the cleanup checklist in
   §4.4 of the master blueprint (old `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`,
   `RAILWAY_ENVIRONMENT_ID` secrets, old Clerk client, old project).

## 6. Local Checks

```bash
tofu fmt -check -recursive infra
for r in infra/envs/oss-demo infra/envs/site infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
  tofu -chdir="$r" init -backend=false -input=false && tofu -chdir="$r" validate
done
bash infra/tests/dry-run.sh          # fake Railway, Cloudflare (DNS, Pages) and Clerk; no secret
trivy config --exit-code 1 --severity HIGH,CRITICAL infra
bash infra/github-app/create-app.sh staging --dry-run
```

Lock files `.terraform.lock.hcl` can be regenerated with
`tofu providers lock -platform=linux_amd64 -platform=darwin_arm64` in each root.
