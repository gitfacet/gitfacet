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
| `modules/site-edge` | Cloudflare edge for the unified public domain: 301 from `www` to the apex (Single Redirect rule) and zone TLS settings |
| `modules/clerk` | OAuth client for the `gfct` CLI, Git JWT template, test organizations |
| `modules/github` | GitHub Actions environment, its variables and secrets, `main` ruleset |
| `envs/oss-demo` | Open-source demo `gitfacet-oss-demo` (`demo.gitfacet.com`) |
| `envs/apex-bridge` | Public apex `gitfacet.com` pointed at a Railway service until `envs/prod` takes it over (§4) |
| `envs/staging`, `envs/prod` | SaaS `gitfacet-saas`, staging and production |
| `scripts/` | Railway and Clerk API calls that providers do not support natively |
| `github-app/` | GitHub App manifest (locked) and creation script |
| `tests/` | Mock services and dry run (`dry-run.sh`) |

The web app image and its Postgres migrations belong to the web package: `web/Dockerfile` and
`web/db/migrate.mjs`. The `railway` module runs these migrations as a pre-deploy command on the
web service (`web_migrate_command` variable, default `node db/migrate.mjs`).

## 2. Bootstrapping the `gitfacet-tfstate` State Database

Each root's state lives in its own schema of the `tfstate` database inside Railway project
`gitfacet-tfstate` ("Git Facet" workspace): `oss_demo`, `staging`, `prod`, and `site`
(`envs/apex-bridge`, which kept the schema of the former landing root). No extra secret is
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
| `CLERK_DNS_RECORDS` (env variable) / `DEMO_CLERK_DNS_RECORDS` | `TF_VAR_clerk_dns_records` |
| `OIDC_ISSUER` (env variable) / `DEMO_OIDC_ISSUER` | `TF_VAR_oidc_issuer` |
| `CLOUDFLARE_API_TOKEN` (secret) | `TF_VAR_cloudflare_api_token` (Cloudflare provider; token scoped to the `gitfacet.com` zone) |
| `CLOUDFLARE_ZONE_ID` (repository variable) | `TF_VAR_cloudflare_zone_id` |
| `CLOUDFLARE_ACCOUNT_ID` (repository variable) | `TF_VAR_cloudflare_account_id`, set directly by `infra-ci.yml` (`envs/apex-bridge` only) |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (GitHub provider); absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
| `GITHUB_APP_ID`, `GITHUB_APP_SLUG`, `…_PRIVATE_KEY`, `…_WEBHOOK_SECRET`, `…_CLIENT_ID`, `…_CLIENT_SECRET` (environment secrets) | `TF_VAR_github_app` (JSON object) |

Repository variables read by workflows: `SAAS_CD_ENABLED` (`cd-saas` feature switch),
`GATEWAY_SAAS_DOCKERFILE` (SaaS gateway Dockerfile), `DEMO_GITHUB_REPO` (repository served by the
demo, decision D5), `DEMO_OIDC_ORG_ID` or `DEMO_ORG_DOMAIN` (optional IdP defense-in-depth
restriction; `.org/users.yaml` is the strict allowlist), `DEMO_OIDC_ISSUER`, and
`DEMO_CLERK_DNS_RECORDS`.

The Railway token is never exported as `RAILWAY_TOKEN`: the Railway CLI would interpret that name
as a project-scoped token.

## 4. DNS on Cloudflare

The `gitfacet.com` zone is hosted by Cloudflare (Free plan); every record is described in
OpenTofu. The API token has rights on this zone for DNS, zone settings, SSL, and dynamic
redirects.

| Domain | Content | Cloudflare record | OpenTofu root |
|---|---|---|---|
| `gitfacet.com` | Unified Next.js web application (`web/`) | Railway CNAME on `@`, proxied, with CNAME flattening, plus the `_railway-verify` TXT (switchable back to Cloudflare Pages, see below) | `envs/apex-bridge` today, `envs/prod` after the takeover below |
| `www.gitfacet.com` | 301 to `https://gitfacet.com`, path and query string kept | Proxied `AAAA 100::` placeholder plus a Single Redirect rule | `envs/apex-bridge` today, `envs/prod` after the takeover (`modules/site-edge`) |
| `git.gitfacet.com` | SaaS gateway | Railway CNAME, DNS only | `envs/prod` |
| `clerk.gitfacet.com` (+ 4 Clerk CNAMEs) | Production Clerk instance | Clerk CNAMEs, DNS only (`var.clerk_dns_records`) | `envs/prod` |
| `demo.gitfacet.com` | Open source demo | CNAME, DNS only | `envs/oss-demo` |
| `clerk.demo.gitfacet.com` (+ 4 Clerk CNAMEs) | Optional dedicated Clerk Production instance for demo | Clerk CNAMEs, DNS only (`var.clerk_dns_records`) | `envs/oss-demo` |
| `staging.gitfacet.com`, `git-staging.gitfacet.com` | Pre-production | CNAME, DNS only | `envs/staging` |
| `clerk.staging.gitfacet.com` (+ 4 Clerk CNAMEs) | Dedicated Staging Clerk Production instance | Clerk CNAMEs, DNS only (`var.clerk_dns_records`) | `envs/staging` |

- **CNAME flattening.** Cloudflare accepts a CNAME on the zone apex `@` and answers it with the
  target's addresses, so the apex can point at another name like any subdomain.
- **DNS only (`proxied = false`) by default.** Railway then sees the real requests, issues and
  renews the TLS certificate itself (ACME), and `git push` / `git clone` on `git.*` and `demo.*`
  avoid the 100 MB request body limit of the Cloudflare Free proxy. Clerk records must stay
  DNS only as well.
- **The apex is the exception: proxied.** Railway documents a proxied CNAME with SSL mode `full`
  for a root domain on Cloudflare. Visitors get the Cloudflare edge certificate; Railway routes
  the name once the `_railway-verify` TXT has verified it, without waiting for its own
  certificate (`envs/apex-bridge`).
- **`www` only exists for the redirect.** Its `AAAA 100::` record (a discard address, never
  reached) is proxied so that Cloudflare receives the requests and answers the 301 itself.
- **Zone settings** (`modules/site-edge`): SSL mode `strict` (Cloudflare checks the origin
  certificate) by default, `full` while the apex points at Railway (Railway answers Cloudflare
  with its `*.up.railway.app` certificate, which `strict` refuses with error 526), always use HTTPS, TLS 1.2 minimum. They cannot be "destroyed": removing them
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

### Public apex bridge (`envs/apex-bridge`)

`envs/apex-bridge` points `gitfacet.com` at a Railway service before `envs/prod` exists. It reuses
the state (schema `site`) and the resource addresses of the former landing root `envs/site`,
deleted in `a45dc8fa` without destroying anything. It manages:

- `module.dns.cloudflare_dns_record.record["landing-route"]`: the apex CNAME, always proxied, whose
  target follows `var.apex_mode`: `railway` (default, the desired state) points at
  `var.railway_target` (`kwcn3rg7.up.railway.app`); `pages` points at the former Pages project
  (`gitfacet-site.pages.dev`, read from the project itself), exactly as before this root;
- `module.dns.cloudflare_dns_record.record["landing-verify"]`: TXT `_railway-verify`, value
  `var.railway_verification`, in both positions;
- `module.edge`: www redirect ruleset and zone settings, with SSL mode `full` in position
  `railway` and `strict` in position `pages`;
- `module.dns.cloudflare_dns_record.record["landing-www"]`: unchanged from the former root;
- the Cloudflare Pages project `gitfacet-site` and its custom domain `gitfacet.com`: kept as the
  way back, never modified (`ignore_changes = all`) nor destroyed (`prevent_destroy`).

Why proxied: on 2026-12-10 the apex pointed at Railway DNS only. Railway verified the TXT record
within a minute, but its certificate was still `VALIDATING_OWNERSHIP` 19 minutes later, so
visitors would have hit a certificate error; the apex was moved to Pages 53 minutes after the
switch. Proxied, visitors keep the Cloudflare certificate and Railway only needs the TXT record.

#### Switching the apex

Each step is one manual dispatch of `infra-ci` on `main` (after this root is merged); no code
change in between. The apply job writes the position and the plan to its job summary.

1. **Rehearsal**: publish the TXT record while the apex stays on Pages. Expected plan:
   `1 to add, 0 to change, 0 to destroy` (only `landing-verify`).

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=pages
   ```

   Check, before going further:

   ```bash
   dig +short TXT _railway-verify.gitfacet.com @1.1.1.1   # "railway-verify=594c…4853"
   curl -sI https://gitfacet.com | grep -iE '^(HTTP|server)'  # still 200 from Cloudflare Pages
   ```

   and, in the Railway dashboard of the service (or `scripts/railway-domain-status.sh` with access
   to its project), that the custom domain `gitfacet.com` is verified (green check, "Cloudflare
   proxy detected" is expected). A "requires update" status on the CNAME is expected while the
   apex still points at Pages. Do not go on until the domain is verified.

2. **Cutover**: point the apex at Railway. Expected plan: `0 to add, 2 to change, 0 to destroy`
   (`landing-route` target, zone SSL `strict` to `full`).

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=railway
   ```

   Check right away, then every few minutes for 30 minutes:

   ```bash
   curl -sI https://gitfacet.com | grep -iE '^(HTTP|server|x-railway)'  # 2xx/3xx from the app, no x-railway-fallback
   curl -sI https://www.gitfacet.com | grep -iE '^(HTTP|location)'      # 301 to https://gitfacet.com/
   ```

   `dig` shows Cloudflare addresses in both positions (the record is proxied). A
   `404 Application not found` with `x-railway-fallback: true`, or a Cloudflare 52x error page,
   means Railway does not route the name: roll back.

3. **Rollback**: point the apex at Pages again. Expected plan: `0 to add, 2 to change,
   0 to destroy`; the TXT record stays.

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=pages
   ```

Plans on pull requests and pushes to `main` always use the default `railway`. After an apply with
`pages` (rehearsal or rollback), they therefore show `2 to change` on purpose until the cutover.

### Takeover by `envs/prod`

`envs/prod` declares the same apex, `www` and edge objects under its own addresses
(`web-route`, `web-verify`, `web-www`, `module.edge`). Cloudflare accepts only one redirect ruleset
per zone phase and one record per name and type, so prod must adopt the existing objects, never
create a second copy. `envs/prod` must also keep the apex as this root leaves it (proxied CNAME,
zone SSL mode `full`); its current code declares the apex DNS only with SSL `strict`, which would
undo the cutover. Before the first prod apply:

1. Note the identifiers: `tofu -chdir=infra/envs/apex-bridge output` (`dns_records`,
   `redirect_ruleset_id`).
2. In `envs/apex-bridge/main.tf`, replace `module "dns"` and `module "edge"` with the blocks
   below (and drop the outputs that read them), then apply `apex-bridge`: the plan must only forget objects (`0 to destroy`). The Pages
   project can be forgotten the same way, or deleted by hand once the rollback path is no longer
   needed.

   ```hcl
   removed {
     from = module.dns
     lifecycle { destroy = false }
   }
   removed {
     from = module.edge
     lifecycle { destroy = false }
   }
   ```
3. In `envs/prod`, add `import` blocks for the adopted objects (Cloudflare provider v5 import
   identifiers), and run the first prod plan: it must show imports and in-place updates only (new
   Railway target and verification value), no creation of these names and no destroy.

   ```hcl
   import {
     to = module.dns.cloudflare_dns_record.record["web-route"]   # former landing-route
     id = "${var.cloudflare_zone_id}/<landing-route id>"
   }
   import {
     to = module.dns.cloudflare_dns_record.record["web-verify"]  # former landing-verify
     id = "${var.cloudflare_zone_id}/<landing-verify id>"
   }
   import {
     to = module.dns.cloudflare_dns_record.record["web-www"]     # former landing-www
     id = "${var.cloudflare_zone_id}/<landing-www id>"
   }
   import {
     to = module.edge.cloudflare_ruleset.www_redirect
     id = "zones/${var.cloudflare_zone_id}/<redirect_ruleset_id>"
   }
   import {
     for_each = toset(["ssl", "always_use_https", "min_tls_version"])
     to       = module.edge.cloudflare_zone_setting.this[each.key]
     id       = "${var.cloudflare_zone_id}/${each.key}"
   }
   ```

4. Once prod is applied, delete `envs/apex-bridge` and its `infra-ci.yml` entries (matrix,
   `apply-apex-bridge` job, dispatch option).

### Migration from GoDaddy

The three SaaS roots used to manage records through the GoDaddy v3 API. They still contain a
`removed { from = module.dns.restapi_object.record, destroy = false }` block so the next plan forgets
those records without contacting GoDaddy. OpenTofu still needs the token-less `restapi` stub while
that state migration is pending. Remove each root's `removed` block, stub, and lock-file entry after
its state has migrated.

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
for r in infra/envs/oss-demo infra/envs/apex-bridge infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
  tofu -chdir="$r" init -backend=false -input=false && tofu -chdir="$r" validate
done
bash infra/tests/dry-run.sh          # fake Railway, Cloudflare DNS/edge, and Clerk; no secret
trivy config --exit-code 1 --severity HIGH,CRITICAL infra
bash infra/github-app/create-app.sh staging --dry-run
```

Lock files `.terraform.lock.hcl` can be regenerated with
`tofu providers lock -platform=linux_amd64 -platform=darwin_arm64` in each root.
