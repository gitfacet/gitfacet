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
| `modules/railway` | SaaS web app, gateway, Postgres, and cache inside a Railway environment; `domain_mode` = `custom` (our domains, DNS records) or `railway` (`*.up.railway.app`), optional `gateway_memory_bytes` |
| `modules/dns` | DNS records in the Cloudflare zone (`cloudflare/cloudflare` v5), DNS only unless `proxied = true` |
| `modules/site-edge` | Cloudflare edge for the unified public domain: 301 from `www` to the apex (Single Redirect rule) and zone TLS settings |
| `modules/clerk` | Clerk OAuth client and Git JWT template, now used by `envs/oss-demo` and `envs/stress` only (staging and prod sign in with Better Auth, see §7) |
| `modules/github` | GitHub Actions environment, its variables and secrets, `main` ruleset |
| `envs/oss-demo` | Open-source demo `gitfacet-oss-demo` (`demo.gitfacet.com`) |
| `envs/apex-bridge` | Public apex `gitfacet.com`: switch between Cloudflare Pages and the production web service, `www` redirect and zone settings (§4) |
| `envs/staging`, `envs/prod` | SaaS staging (`gitfacet-saas`) and production (`gitfacet-saas-prod`) |
| `envs/stress` | Load-test environment `gitfacet-stress`: gateway only during a `stress.yml` run (§9) |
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
| `BETTER_AUTH_SECRET` (environment secret, staging and production) | `TF_VAR_better_auth_secret` → `BETTER_AUTH_SECRET` of the `web` service |
| `BETTER_AUTH_API_KEY` (environment secret) | `TF_VAR_better_auth_api_key` → `BETTER_AUTH_API_KEY` of `web` (Better Auth Infrastructure: dashboard and email) |
| `GOOGLE_CLIENT_ID` (environment variable) / `GOOGLE_CLIENT_SECRET` (environment secret) | `TF_VAR_google_client_id` / `TF_VAR_google_client_secret` |
| `CLERK_SECRET_KEY` | `CLERK_API_KEY` (Clerk provider) and `TF_VAR_clerk_secret_key` (oss-demo and stress; staging and prod only until their first Better Auth apply) |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` | `TF_VAR_clerk_publishable_key` |
| `CLERK_DNS_RECORDS` (env variable) / `DEMO_CLERK_DNS_RECORDS` | `TF_VAR_clerk_dns_records` |
| `OIDC_ISSUER` (env variable) / `DEMO_OIDC_ISSUER` | `TF_VAR_oidc_issuer` |
| `CLOUDFLARE_API_TOKEN` (secret) | `TF_VAR_cloudflare_api_token` (Cloudflare provider; token scoped to the `gitfacet.com` zone) |
| `CLOUDFLARE_ZONE_ID` (repository variable) | `TF_VAR_cloudflare_zone_id` |
| `CLOUDFLARE_ACCOUNT_ID` (repository variable) | `TF_VAR_cloudflare_account_id`, set directly by `infra-ci.yml` (`envs/apex-bridge` only) |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (GitHub provider); absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
| `DEMO_GITHUB_TOKEN` (optional secret) | `TF_VAR_demo_github_token`, set directly by `infra-ci.yml` and `cd-railway.yml` (`envs/oss-demo` only): the demo's `GITHUB_TOKEN`; absent → the value set in Railway is kept |
| `GH_APP_ID`, `GH_APP_SLUG`, `…_PRIVATE_KEY`, `…_WEBHOOK_SECRET`, `…_CLIENT_ID`, `…_CLIENT_SECRET` (environment secrets; GitHub Actions forbids secret names starting with `GITHUB_`) | `TF_VAR_github_app` (JSON object) |

`infra/github-app/create-app.sh <staging|production>` creates the GitHub App and writes these six
secrets. It does not open a browser: it prints `http://127.0.0.1:8765/` and waits up to 10 minutes
(override with `GITHUB_APP_LISTEN_TIMEOUT`, in seconds) for the "Create GitHub App" click. Right
after GitHub returns the one-time credentials, it saves the raw response to
`${XDG_STATE_HOME:-~/.local/state}/gitfacet/github-app-<env>.json` (mode 600) before writing
any secret, and deletes that file once all six secrets are written. If a secret write fails, rerun
with `--from-file <that path>` to retry without creating a new App. GitHub App names are globally
unique: delete an earlier App with the same name first, or set `GITHUB_APP_NAME`.

Repository variables read by workflows: `SAAS_CD_ENABLED` (`cd-saas` feature switch),
`STAGING_E2E_ENABLED` (runs the two-tenant E2E in `cd-saas` and creates its Clerk test tenants,
see §7), `STAGING_E2E_TENANTS_ENABLED` (creates the Clerk test tenants alone, before the E2E is
switched on, see §7), `PROD_INFRA_ENABLED`
(allows the prod plan in `infra-ci` and the production jobs of `cd-saas`, see §7),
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
| `gitfacet.com` | Unified Next.js web application (`web/`), served by the production `web` service | CNAME on `@`, proxied, with CNAME flattening, to Cloudflare Pages (`pages`, default) or to the production web custom domain (`railway`), plus the `_railway-verify` TXT once production exists (see below) | `envs/apex-bridge` (the Railway custom domain itself: `envs/prod`) |
| `www.gitfacet.com` | 301 to `https://gitfacet.com`, path and query string kept | Proxied `AAAA 100::` placeholder plus a Single Redirect rule | `envs/apex-bridge` (`modules/site-edge`) |
| `git.gitfacet.com` | SaaS gateway | Railway CNAME, DNS only | `envs/prod` |
| `demo.gitfacet.com` | Open source demo | CNAME, DNS only | `envs/oss-demo` |
| `clerk.demo.gitfacet.com` (+ 4 Clerk CNAMEs) | Optional dedicated Clerk Production instance for demo | Clerk CNAMEs, DNS only (`var.clerk_dns_records`) | `envs/oss-demo` |
| `staging.gitfacet.com`, `git-staging.gitfacet.com` | Pre-production | CNAME, DNS only | `envs/staging` |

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
- **Zone settings** (`modules/site-edge`, applied by `envs/apex-bridge` only): SSL mode `full`
  (Railway answers Cloudflare with its `*.up.railway.app` certificate, which `strict` refuses with
  error 526; trade-off below), always use HTTPS, TLS 1.2 minimum. They cannot be "destroyed":
  removing them from the code only stops managing them.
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

### Public apex (`envs/apex-bridge`)

`gitfacet.com` is served by the `web` service of production: `envs/prod` creates it in the Railway
workspace "Git Facet" together with its Railway custom domain `gitfacet.com`. Production does not
publish the apex in DNS. `envs/apex-bridge` owns the public apex and everything zone-wide:

- `module.dns.cloudflare_dns_record.record["landing-route"]`: the apex CNAME, always proxied. Its
  target follows `var.apex_mode`:
  - `pages` (the default): the former Cloudflare Pages project (`gitfacet-site.pages.dev`, read
    from the project itself), exactly as before this root;
  - `railway`: the CNAME target of the production web custom domain.
- `module.dns.cloudflare_dns_record.record["landing-verify"]`: the ownership TXT record that
  Railway asks for (`_railway-verify`), in both positions, once production exists.
- `module.dns.cloudflare_dns_record.record["landing-www"]` and `module.edge` (www redirect ruleset,
  zone settings): unchanged from the former landing root.
- The Cloudflare Pages project `gitfacet-site` and its custom domain `gitfacet.com`: kept as the
  way back, never modified (`ignore_changes = all`) nor destroyed (`prevent_destroy`).

It reuses the state (schema `site`) and the resource addresses of the former landing root
`envs/site`, deleted in `a45dc8fa` without destroying anything.

**Where the Railway values come from.** `envs/prod` exports the output `web_domain` (CNAME target,
verification name and value, from `modules/railway`). `envs/apex-bridge` reads it from the prod
state with `terraform_remote_state`. Nothing Railway-specific is written in the code.

- Reading a state that does not exist is an error in OpenTofu, so the read is conditional:
  `infra/scripts/apex-position.sh` looks at both states (read-only, `tofu state pull`) and hands
  production to OpenTofu (`TF_VAR_production_state`) only when its state exists, can be read, and
  has a `web_domain` output for `gitfacet.com` with a CNAME target. On the Postgres backend a
  missing state reads as an empty document (empty `lineage`), which counts as "no state".
- Without a usable production state (none yet, unreadable, no output, wrong domain, empty target),
  the script prints a warning and production is not read:
  - `railway` fails at plan time with "apex_mode = railway needs the web_domain output of
    infra/envs/prod with a CNAME target (…). Nothing was changed", before any write;
  - `pages` still works, so the way back never depends on production. The TXT record stays as last
    applied (the script passes it from this root's own state as `TF_VAR_kept_verification`),
    neither deleted nor required.
- The TXT record is only created with a non-empty value.

**Why proxied.** On 2026-12-10 the apex pointed at Railway DNS only. Railway verified the TXT
record within a minute, but its certificate was still `VALIDATING_OWNERSHIP` 19 minutes later, so
visitors would have hit a certificate error; the apex went back to Pages 53 minutes after the
switch. Railway documents a proxied CNAME with SSL mode `full` for a root domain on Cloudflare:
visitors keep the Cloudflare certificate and Railway only needs the TXT record.

**SSL mode `full` in both positions (trade-off).** The switch changes the apex record and nothing
else, so the zone SSL mode stays `full` whichever way the apex points.

- Traffic between Cloudflare and the server stays encrypted, but Cloudflare no longer checks the
  server certificate (`strict` would refuse the `*.up.railway.app` certificate with error 526).
- Today the only proxied name that reaches a server is the apex (`www` is answered by Cloudflare
  itself, every other record is DNS only), so the relaxed check only concerns `gitfacet.com`.
- Later hardening: keep the zone on `strict` and apply `full` to `gitfacet.com` alone with a
  Cloudflare configuration rule. That needs an extra permission on the API token (configuration
  rules), so it is left out for now.

**Position input.** The `apex_mode` input of `infra-ci` is `keep` by default: re-apply the
position recorded in the `apex-bridge` state (`pages` when there is none). `pages` and `railway`
are explicit choices. Pull request plans also use `keep`, so after the cutover they show no
change instead of a move back to Pages.

**Plan guard.** The apply job runs `infra/scripts/apex-plan-guard.sh` on the saved plan
(`tofu show -json`) between plan and apply. It fails closed: an unreadable document, an errored
plan, any action other than create, update or no-op, and any change to another resource are
refused. The apex record may only be updated in place, keeping its name, type `CNAME` and the
proxy; the TXT record needs a non-empty value; the SSL setting may only become `full`. A refused
plan applies nothing.

**Go / no-go before `railway`.** When the requested position is `railway`, the apply job runs
`infra/scripts/apex-cutover-probe.sh` before planning and stops on "no go" (step 4 below).

**Job condition.** `apply-apex-bridge` runs on a manual dispatch on `main` only. `pages` (the way
back) runs even if `verify` failed, so a rollback is never blocked by an unrelated check;
`railway` and `keep` need a green `verify`.

**What `verify-production` checks** (`cd-saas.yml`, `infra/scripts/verify-production-web.sh`). It
reads the position from the apex-bridge state (`apex-position.sh`, three attempts):

- `railway`: `https://gitfacet.com/api/health` must answer 200 with `{"ok":true}` (a body only the
  web app produces, so a static site answering 200 everywhere fails) and `/sign-in` 200, or the
  job fails and `rollback-production` runs;
- `pages`: the gateway check only. The web service is probed for information through the Railway
  edge with the name `gitfacet.com` (never a failure), and the job summary says that the public
  front is not cut over yet;
- position unknown (state database unreadable): the public front is checked as for `railway`,
  but a failure is only a warning. A rollback must follow a proven breakage of the deployment,
  not an unreadable state, and with the position unknown a failure cannot be pinned on it.
  Accepted trade-off: if the state database stays unreadable after three attempts while the apex
  really points at Railway and the front is broken, the job only warns and does not roll back.

#### Sequence

Each step after the merge is either a production deployment or one manual dispatch of `infra-ci`
on `main`; there is no code change in between. The apply job writes the position, the plan and
the guard verdict to its job summary.

1. **After the merge, first `pages` apply.** Expected plan: `0 to add, 1 to change, 0 to destroy`
   (zone SSL `strict` to `full`); the apex stays on Pages. (`keep` gives the same plan here.)

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=pages
   ```

2. **First production apply** (`cd-saas.yml`, with `PROD_INFRA_ENABLED`). It creates the `web`
   service and its custom domain `gitfacet.com`, and no apex record or zone setting.

   Before it, a one-time manual clean-up: `gitfacet.com` was once attached by hand, as a custom
   domain, to a Railway service created outside OpenTofu. That attachment must be removed, in the
   Railway dashboard (that service → Settings → Networking → the `gitfacet.com` custom domain →
   delete), by someone with access to the Railway project holding that service. No command does
   it: the resource is not in any OpenTofu state, and this repository never changes resources it
   does not own. If it is still there, the production apply fails while creating
   `module.railway.railway_custom_domain.web` with the error Railway returns for a domain already
   in use (the exact wording has not been observed); nothing else is undone, and the apply can be
   re-run after the clean-up.

3. **`pages` apply again**, to publish the TXT record now that production exists. Expected plan:
   `1 to add, 0 to change, 0 to destroy` (`landing-verify`); the apex stays on Pages.

4. **Go / no-go probe.** The cutover dispatch runs it by itself and stops on "no go"; running it
   by hand first (read-only) avoids a failed dispatch. It needs the connection string of the
   state database, printed by the bootstrap script without creating anything (Railway API token
   in `RAILWAY_API_TOKEN`):

   ```bash
   export "$(bash infra/bootstrap/create-tfstate-db.sh --print-only --print | grep '^PG_CONN_STR=')"
   eval "$(bash infra/scripts/apex-position.sh)"
   bash infra/scripts/apex-cutover-probe.sh gitfacet.com "$railway_target" "$verification_name" "$verification_value"
   ```

   It checks that the TXT record is visible on public DNS (`1.1.1.1`), then asks the Railway edge
   for `/`, `/api/health` and `/sign-in` under the name `gitfacet.com`
   (`curl --connect-to gitfacet.com:443:<target>:443 -k`), before any visitor is sent there.
   - **Go**: no `x-railway-fallback` header, `/api/health` 200 with `{"ok":true}` and `/sign-in`
     200.
   - **No go**: a 404 with `x-railway-fallback: true` (Railway does not route the name), any 5xx,
     or a missing TXT record. Do not cut over.

5. **Cutover.** Expected plan: `0 to add, 1 to change, 0 to destroy` (only `landing-route`).

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=railway
   ```

   Then check, right away and for 30 minutes:

   ```bash
   curl -sI https://gitfacet.com/sign-in | grep -iE '^(HTTP|x-railway)'  # 200, no x-railway-fallback
   curl -sI https://www.gitfacet.com | grep -iE '^(HTTP|location)'       # 301 to https://gitfacet.com/
   ```

   `dig` shows Cloudflare addresses in both positions (the record is proxied). A 404 with
   `x-railway-fallback: true`, or a Cloudflare 52x error page, means Railway does not route the
   name: roll back.

6. **Rollback.** Expected plan: `0 to add, 1 to change, 0 to destroy` (only `landing-route`); the
   TXT record and SSL `full` stay.

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=pages
   ```

Plans on pull requests and manual runs use the default `keep`: no change after the cutover or the
rollback, as long as nothing else differs. A dispatch with the default input re-applies the
recorded position; it is never a rollback.

#### Manual way back

The scripted rollback (`apex_mode=pages`) does not depend on production: it works even when the
production state is unreadable or has lost its output (see above). It does need the state
database of this root. If that is down (it is hosted on Railway):

1. In the Cloudflare dashboard, zone `gitfacet.com` → DNS → Records, edit the CNAME record of
   `gitfacet.com`: target `gitfacet-site.pages.dev`, proxy status **Proxied** (orange cloud).
   Leave the `_railway-verify` TXT record and the SSL mode as they are.
2. Once the state database is back, align the code with reality:

   ```bash
   gh workflow run infra-ci.yml --ref main -f apply=apex-bridge -f apex_mode=pages
   ```

   Its plan must show no change. Any change in it means something else differs: read it before
   letting another apply run.

#### When the guard refuses the way back

The plan guard refuses the whole plan as soon as one change falls outside its list. So an
unrelated drift (for example `www` or the redirect rule edited in the Cloudflare dashboard, which
the plan then wants to put back) also blocks `apex_mode=pages`. The job summary then shows
"Plan guard: refused" with the drifting resources. What to do, in this order, by the person running
the rollback (they need access to the Cloudflare dashboard of the zone):

1. Send visitors back first: step 1 of the manual way back above (apex CNAME to
   `gitfacet-site.pages.dev`, proxied), in the dashboard.
2. Read the refused plan in the job summary: each refused line names a resource and the change
   OpenTofu wants to make to it.
3. Undo each of those drifts in the dashboard so that the zone matches the code again (`www`:
   `AAAA 100::`, proxied; the redirect rule: as described in `modules/site-edge`). If the drift is
   in fact wanted, change the code instead, through a reviewed pull request, before going on.
4. Dispatch `apex_mode=pages` again. Its plan must show no change, or only the apex record.

The guard is never bypassed: not by editing `apex-plan-guard.sh` on a branch, not by applying by
hand. Changing it is a code change like any other, reviewed and merged to `main` first.

### Migration from GoDaddy

The three SaaS roots used to manage records through the GoDaddy v3 API. They still contain a
`removed { from = module.dns.restapi_object.record, destroy = false }` block so the next plan forgets
those records without contacting GoDaddy. OpenTofu still needs the token-less `restapi` stub while
that state migration is pending. Remove each root's `removed` block, stub, and lock-file entry after
its state has migrated.

## 5. Open-source demo deployment

`envs/oss-demo` describes the whole demo (`gitfacet-oss-demo`, `demo.gitfacet.com`). Its gateway
runs the private image `ghcr.io/gitfacet/gitfacet-gateway-oss`, built from `dist/release/`:

1. `cd-railway.yml` (after `cd-e2e-live` on `main`, or a manual run on `main`) builds the image,
   pushes it, checks that an anonymous pull is refused (`scripts/ghcr-assert-private.sh`), then runs
   `tofu apply -var gateway_image=<image by digest>` on `envs/oss-demo`. OpenTofu waits for the
   Railway deployment to answer `/ready` (`wait_for_deployment`) and fails the job otherwise; the
   previous deployment keeps serving.
2. `infra-ci` plans and applies (`apply: oss-demo`) with the image last applied, read from the
   state output `deployed_image` (a `:bootstrap` placeholder in the plan before the first
   deployment). A manual apply never changes the image, and only works once `cd-railway` has
   deployed the demo once (it reads `deployed_image`).
3. `GITHUB_TOKEN` of the demo: while the `DEMO_GITHUB_TOKEN` secret is absent, the value set in
   Railway is kept (`preserve_variables`); once it exists, OpenTofu sends it as a write-only secret
   variable and preserves nothing.

The Railway command-line tool is no longer used. The old secrets `RAILWAY_TOKEN`,
`RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` and `RAILWAY_PROJECT_ID` are read by no workflow;
deleting them, the old Clerk client and the old `gitfacet-demo` project follows §4.4 of the master
blueprint.

Read-only inventory of the workspace (projects, services, image or repository sources, Railway and
custom domains, latest deployment, volumes; never a variable): run `infra-ci` manually with
`inventory: true` (`scripts/railway-inventory.sh`); the tables land in the job summary.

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

## 7. SaaS Delivery: First Deployment, E2E, and Production Guard

`cd-saas` runs `build` → `deploy-staging` → `smoke-staging` → `e2e-staging` → `deploy-production`
→ `verify-production`, with `rollback-staging` and `rollback-production` on failure.

### Sign-in and the OIDC issuer (Better Auth)

Staging and production sign in with Better Auth inside the web app (`web/lib/server/auth.ts`),
which is also the OIDC issuer the gateway trusts: `https://<web domain>/api/auth` (keys at
`/api/auth/jwks`). Users, workspaces (organizations), sessions and the issuer's signing keys live
in the web service's Postgres; the `gfct` public client is seeded by migration
`0005_better_auth.sql`. There are no Clerk DNS records or issuer wait anymore: the gateway's
`/ready` check passes once the `web` service of the same apply answers.

Set in each GitHub environment (`staging`, `production`, and the plan environments
`staging-plan`, `production-plan`), never at repository level:

- `BETTER_AUTH_SECRET` (secret): `openssl rand -base64 32`, a different value per environment. It
  signs sessions and encrypts the signing keys stored in Postgres: rotating it signs everyone out
  and makes the stored keys unreadable.
- `BETTER_AUTH_API_KEY` (secret): from the Better Auth dashboard. Sign-in codes, email
  verification and invitations are sent through it; production refuses to start an email flow
  without it.
- `GOOGLE_CLIENT_ID` (variable) and `GOOGLE_CLIENT_SECRET` (secret), optional: a Google OAuth web
  client with redirect URI `https://<web domain>/api/auth/callback/google`.

Both roots also give the gateway `GITFACET_TOKEN_ENDPOINT` (`https://<web domain>/api/oauth/token`),
which `gfct` reads from discovery to sign service accounts in.

`infra/scripts/assert-auth-config.sh` checks the values above before every apply. The first apply on Better
Auth also forgets the Clerk objects of `module.clerk` (a `removed` block; nothing is deleted at
Clerk) and destroys the Clerk CNAMEs; it still reads `CLERK_SECRET_KEY` for that. Afterwards,
drop the `clerk` provider from `envs/staging` and `envs/prod` and `CLERK_SECRET_KEY` from their
jobs, then delete the Clerk applications by hand.

### First deployment and the OIDC issuer (oss-demo and stress: Clerk)

The rest of this section describes the former Clerk set-up, still used by `envs/oss-demo` and
`envs/stress`.

The gateway's Railway health check is `/ready`, which answers 200 only once the gateway has read
the OIDC issuer's discovery document and signing keys. The issuer
(`https://clerk.staging.gitfacet.com`, `https://clerk.gitfacet.com` in production) only exists
once its Clerk DNS records are in place **and** Clerk has verified the domain and issued its
certificates. So in each root the Clerk records live in their own module instance, `dns_clerk`,
that depends on nothing from Railway, and `module.railway` depends on it.

**Order for a new environment.** Every step is a command, run from a terminal or by the pipeline.

0. Add the environment's entry to `infra/bootstrap/clerk-instances.json` (application name,
   production domain, instance type, GitHub environments) and merge it.
1. `bash infra/bootstrap/clerk-instance.sh apply <env>` (from a machine where `clerk auth login`
   and `gh auth login` were run): creates the Clerk application and its production instance on
   the declared domain if they do not exist yet, checks what Clerk returned, then publishes
   `CLERK_SECRET_KEY`, `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `OIDC_ISSUER` and
   `CLERK_DNS_RECORDS` to the GitHub environments of `infra/bootstrap/clerk-instances.json`.
   Run `check <env>` first to see what it would do (exit 0 in sync, 2 would change).
2. The pipeline creates the DNS records: `deploy-staging` (or `deploy-production`) runs
   `infra/scripts/clerk-dns-records-check.sh` (fails at once if `CLERK_DNS_RECORDS` is unusable),
   then `tofu apply -target=module.dns_clerk` (only the Clerk records, no Railway change), then
   waits at most 15 minutes for the issuer (`infra/scripts/oidc-issuer-wait.sh <issuer> 900 <env>`).
3. While the pipeline waits: `bash infra/bootstrap/clerk-instance.sh verify <env>` asks Clerk to
   check the new records and waits until DNS and certificates are complete (a pending mail check
   is only a warning; it stops after `CLERK_VERIFY_TIMEOUT`, 900 s by default, and says how to
   resume).
4. The pipeline continues: once the issuer answers, the full `tofu apply` deploys web, then the
   gateway, then the Railway DNS records.

If the issuer does not answer in time, the job stops at step 2 with an error naming
`clerk-instance.sh verify <env>`. Nothing was deployed on Railway, so `rollback-staging` does not
run, and the images stay in the registry. Run `verify`, then `gh run rerun <run id> --failed`:
only the failed job and the jobs after it run again, `build` is not repeated, and the targeted
apply is a no-op.

**What the bootstrap script guarantees.** It never deletes an application or an instance, never
changes a domain and never rotates a key: when Clerk differs from the declaration it stops and
says how. A second `apply` sends no write. Secret keys are requested only for the application
being converged, never printed, and reach `gh secret set` on standard input. Secrets cannot be
read back from GitHub, so `apply` writes them when missing or newly created, or with
`--rewrite-secrets`. Credentials: the logged-in `clerk` tool, or `CLERK_PLATFORM_API_KEY` (an
account-level `ak_` key); `CLERK_PLATFORM_API_URL` must stay unset (or `https://api.clerk.com`),
since the `clerk` tool would send its session to any other address. The `staging-plan` and
`production-plan` environments receive the same values, so pull request plans (`infra-ci`) use
the right instance.

**What `check` cannot see.** GitHub never returns a secret's value, so `check` compares only the
variables and the presence of `CLERK_SECRET_KEY` and `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`. It still
says "in sync" after a key was rotated in Clerk, or when GitHub already held keys of another
instance before an existing application was adopted. Remedy: `bash
infra/bootstrap/clerk-instance.sh apply <env> --rewrite-secrets`. `infra/scripts/assert-clerk-config.sh`
(run by `cd-saas` and by the staging plan) catches the second case at run time: it asks Clerk's
Backend API (`GET /v1/domains` with the secret key) which instance the key belongs to and fails
unless it is the issuer's.

**`staging-plan` and `production-plan` are unprotected on purpose.** Any pull request branch of
this repository (never a fork: GitHub gives forks no secrets) can read them, so every
same-repository branch gets the live secret key of staging and of production. That is what lets
pull requests plan against the real instances; the alternative is plans without Clerk.

**When this change reaches `main`.** Run `bash infra/bootstrap/clerk-instance.sh apply staging`
before merging it, so that `staging-plan` exists and holds the staging values: from then on the
staging plan of every pull request reads it, and fails at `assert-clerk-config.sh` without it.

**Next step, parked: applications managed by OpenTofu.** Clerk's account-level Platform API can
create applications, production instances and domains, so a `clerk_app` resource in a provider
could replace this script. It is parked until Clerk offers an account-level key that can be
limited to some applications: today an `ak_` key acts on every application of the workspace,
including ones this project must not touch, and it would sit in CI. Until then the bootstrap
runs from a logged-in machine.

### A failed Railway deployment

The shared GraphQL helper keeps its production defaults of four attempts, a two-second initial
backoff and a 60-second request limit. Tests may set `RAILWAY_GQL_RETRY_DELAY=0` to retain all
four attempts without waiting, or `RAILWAY_GQL_MAX_TIME` to choose a positive integer request
timeout. Invalid values fail explicitly.

- **Deployment check after the apply.** The provider does not wait for a service whose settings
  did not change, so the apply can succeed while that service's latest deployment is still failed.
  Right after the full apply, `infra/scripts/assert-railway-deployments.sh` fails the job when the
  latest deployment of a service is `FAILED`, `CRASHED` or `REMOVED`, warns on any other status
  that is not `SUCCESS`, `SLEEPING` or `SKIPPED`, and fails closed when Railway cannot be read
  after three attempts.
- **Logs in the job.** When the apply or that check fails, the next step
  (`infra/scripts/railway-deploy-logs.sh`) prints the last 100 log lines of every service whose
  latest Railway deployment did not succeed. Build logs are always printed. Deploy logs are printed
  for a `FAILED` deployment (it never passed its health check, so it served no traffic); for any
  other status (`CRASHED` after serving traffic…) they can hold customer data, so in production
  the step prints only the deployment id and status, and in staging the logs. The environment is
  the root's folder name: only `infra/envs/staging` counts as staging. It asks Railway only for
  deployments and logs — plus a secret-free `ProjectOrphans` query of services, volumes, and
  environments when OpenTofu state holds no service yet — never for variables, and never fails the job.
- **A failed first deployment is updated on the next run, not replaced.** `lachieh/railway` saves
  a new service in the state before waiting for its first deployment, so when that deployment
  fails OpenTofu marks the service tainted. Replacing it would fail at plan ("Railway resource
  already exists"), so before each apply `infra/scripts/untaint-railway-services.sh` untaints
  tainted `railway_service` resources. The apply then updates the service in place and waits for
  its new deployment. If nothing changed since the failed run, the apply starts no deployment: fix
  the cause (image or variables) first.
- **Initial Railway recovery.** `infra/scripts/railway-prepare-apply.sh` takes the configured
  josh cache volume name (`josh-cache-staging` in staging to avoid Railway's 48-hour soft-delete
  window on deleted volumes, `josh-cache` in prod), removes only unattached matching cache volumes
  and zero-instance `web` or `gateway` stubs left by a partial apply while verifying every delete
  mutation result. When `web` is absent it first creates the services with CDN disabled, then the
  workflow's normal apply enables the configured CDN. A complete state takes a no-op fast path.
  After renaming a cache volume to bypass a 48-hour tombstone (such as the retired `josh-cache` in
  `gitfacet-saas`), run `infra-ci.yml` with `inventory = true` once 48 hours have elapsed to
  confirm Railway purged the old unattached volume, or delete it manually from the Railway dashboard
  / via `volumeDelete` if it is still live so it does not continue billing.
- **Variables checked against the code.** Dry-run step 16 (`infra/tests/service-env.py`) fails
  when a service lacks a variable its image requires, or sets one its image never reads. Both
  lists come from the code in `server/` and `web/`.

### Smoke check (always) and two-tenant E2E (`STAGING_E2E_ENABLED`)

`smoke-staging` needs no tenant data: Railway domains verified with valid certificates, web
`/api/health` answering `{"ok":true}` and `/sign-in` answering 200, gateway `/healthz` and
`/ready` answering 200, gateway `/.well-known/oauth-protected-resource` announcing the expected
issuer, and an anonymous git request refused with 401 (`tests/e2e/smoke-deployed.sh`).

`e2e-staging` (`tests/e2e/run-saas-tenants.sh`) runs only when the repository variable
`STAGING_E2E_ENABLED` is `true`. Before setting it, all of the following must hold:

1. **GitHub App installations.** "GitFacet Staging" (`gitfacet-staging`) installed with access to
   `gitfacet/e2e-tenant-a` and `gitfacet/e2e-tenant-b`. Constraint from the schema
   (`web/db/migrations/0002_github_installations.sql`): an installation belongs to exactly one
   workspace (`github_installations.installation_id` is the key and carries one `workspace_id`;
   `workspace_repos` points to it through `(github_app_installation_id, workspace_id)`), and a
   GitHub account has at most one live installation. Both repositories are under the `gitfacet`
   account, so they share one installation and cannot belong to two different workspaces. Either
   move one test repository to another GitHub account (its own installation), or change the
   schema. This is not solved here.
2. **Test tenants (to be rebuilt).** Staging no longer uses Clerk, so these tenants and the token
   minting below must move to the web app (service accounts with client credentials) before
   `STAGING_E2E_ENABLED` is turned on. Formerly: the staging apply created the two test organizations and their
   passwordless users (`e2e_tenants`, addresses in `@gitfacet.test`) only when
   `STAGING_E2E_ENABLED` or `STAGING_E2E_TENANTS_ENABLED` is `true` (OpenTofu variable
   `e2e_tenants_enabled`, set by `cd-saas` and `infra-ci`); otherwise it creates none, and deletes
   any created earlier. To get the IDs needed below before switching the E2E on, set
   `STAGING_E2E_TENANTS_ENABLED` to `true` first and let one deployment run.
3. **Rows in the web database** (staging Postgres on Railway). For each tenant `t` in
   `tenant-a`, `tenant-b`:
   - `workspaces`: `clerk_org_id` = the Clerk organization ID from the `e2e_org_ids` output of
     `envs/staging`, `slug` and `name` (for example `e2e-tenant-a`);
   - `github_installations`: `installation_id`, `workspace_id`, `clerk_org_id`, `account_id`,
     `account_login`, `account_type`, `repository_selection`, `html_url`, `installed_by_user_id`
     (the tenant's Clerk user from `e2e_user_ids`), `installed_by_github_id`,
     `installed_by_github_login`, `status = 'active'`;
   - `workspace_repos`: `workspace_id`, `github_repo = 'gitfacet/e2e-<t>'`, `github_repo_id`
     (GitHub numeric ID, must not be NULL), `github_app_installation_id`, `default_branch`,
     `enabled = true`.

   `POST /api/internal/repo-token` (`web/lib/server/store.ts`, `findRepoForOrgs`) answers 403
   unless such a row joins an active installation of a workspace whose organization the user
   belongs to. The normal way to create these rows is the web app's installation flow (an
   organization admin installs the App from the web app, the webhook and the sync fill the
   tables); inserting them by hand works too.
4. **Git tokens for a Clerk production instance.** `infra/scripts/clerk-mint-git-token.sh` refuses
   any key not starting with `sk_test_`, and it creates a session with `POST /v1/sessions`, which
   Clerk reserves for development instances. Staging uses a production instance (`sk_live_`), so
   the script needs another way to obtain a session for the test user, for example a sign-in token
   (`POST /v1/sign_in_tokens`) consumed through the instance's Frontend API, before calling
   `POST /v1/sessions/{session_id}/tokens/git-acl-staging`. The `sk_test_` guard must then be
   relaxed for this staging instance only, never for production.
5. **Other inputs** already expected by the script: secret `CD_E2E_GITHUB_TOKEN` (write access to
   both test repositories, used to reset them), and on first live run, confirm
   `SAAS_REPO_URL_TEMPLATE` (default `{gateway}/{repo}.git`) and `SAAS_PERMISSION_SUBJECT` (default:
   the test account email).

### Production guard (`PROD_INFRA_ENABLED`)

The GitHub `production` environment has no protection rule: required reviewers are not available
for a private repository on the current plan. Nothing that builds, publishes, or deploys for
production runs unless the repository variable `PROD_INFRA_ENABLED` is `true` **and**, in the same
run, `smoke-staging` succeeded **and** `e2e-staging` either succeeded or was skipped because
`STAGING_E2E_ENABLED` is not `true` (its prerequisites above are not met yet). A failed or
cancelled `e2e-staging` blocks production. `rollback-production` also
requires the variable. `infra-ci` reads the same variable to allow the prod plan, so a single switch
says "production is managed". A manual `cd-saas` dispatch with `target: production` deploys
nothing: only a run triggered by `ci` on `main` deploys production. `deploy-production` first checks that the commit is still the
head of `main` (`infra/scripts/assert-main-head.sh`) and stops before building anything otherwise,
so re-running an old run (possible for 30 days) never ships an older commit. Jobs that deploy use
`!cancelled()`, so cancelling a run stops them; only the rollback jobs keep `always()`.

## 8. Edge Cache (Railway CDN) on `web`

`module.railway` turns on [Railway's CDN](https://docs.railway.com/networking/cdn) for the `web`
service only (`cdn` block of `railway_service.web`, variable `web_cdn_enabled`, default `true` in
`envs/staging` and `envs/prod`). The `gateway` service carries `cdn = { enabled = false }`, so
git traffic never goes through the cache, even if someone switches it on in the dashboard.

**What is cached.** Railway caches `GET`/`HEAD` requests without an `Authorization` header, keyed by
method, host, path, and query string; cookies are not part of the key. With `html_caching =
"never"`, only these responses of `web/` end up in the cache:

- build assets under `/_next/static/*` (`public, max-age=31536000, immutable`; their names change
  with each build);
- `/llms.txt` (`public, max-age=3600`, the same text for everyone).

**What is never cached.** Railway skips any response with `Cache-Control: private` or `no-store`,
with `Set-Cookie`, or with `Vary: Cookie`, and never caches other methods:

- every page, the landing page (`/home`) and the repository reader (`/<workspace>/gh/…/read/…`)
  included: Next.js renders them on demand and answers `private, no-cache, no-store`, and HTML is
  never cached anyway (`html_caching = "never"`);
- every `/api/*` route (`no-store` from `web/next.config.ts`): `/api/health`, the GitHub App
  callback, install and webhook, and `/api/internal/repo-token`, which the gateway also calls over
  the private network, where the CDN does not apply;
- sign-in redirects (`307` without a freshness directive).

Railway also caches responses whose `Content-Type` looks static (images, fonts, CSS, JavaScript,
PDF, CSV…) by default, even without `Cache-Control`. A route that returns repository content
with such a type must send `Cache-Control: private, no-store`, or it would be shared between
members. `infra/tests/dry-run.sh` (step 15) checks the `/api` rule and the planned `cdn` blocks.
`web/next.config.ts` therefore makes every path private and no-store except an explicit public
list, and `web/lib/cache-policy.test.ts` walks every page and route of `web/app` and fails on any
route a shared cache could store that is not on that list.

**Verify after a deployment.** The edge adds `x-cache` (`HIT`, `MISS`, `STALE`, or `DYNAMIC` for
an uncacheable answer) and, on a hit, `age`:

```bash
asset=$(curl -s https://staging.gitfacet.com/home | grep -o '/_next/static/[^"]*\.js' | head -1)
curl -sI "https://staging.gitfacet.com$asset" | grep -iE '^(x-cache|age):'   # 2nd call: HIT
curl -sI https://staging.gitfacet.com/home | grep -i '^x-cache:'              # DYNAMIC
curl -s https://staging.gitfacet.com/.railway/cdn-trace                       # edge location
```

**Purge.** Every successful deploy purges everything (`purge_on_deploy = "all"`), rollbacks
included. By hand: **Purge All** in the service's **Edge** settings, or `railway cdn purge all`
in the linked project (purge is per service; it reaches every edge location in about 10 s).

**Switch it off.** Set the default of `web_cdn_enabled` to `false` in `infra/envs/<env>/variables.tf`
and apply (or `TF_VAR_web_cdn_enabled=false` for a local plan). The module then sends
`enabled = false`; removing the block would leave Railway's setting as it was. The change applies
without a redeploy.

## 9. Load-Test Environment (`envs/stress`, `stress.yml`)

A load-test run deploys the open-source gateway built from `dist/` at the dispatched commit into
its own Railway project, `gitfacet-stress`, in front of a GitHub repository that holds only the
synthetic dataset of `tests/e2e/load/gen-repo.py`, runs `tests/e2e/load/remote.sh` against it
from the GitHub runner, and turns the gateway off again. `.github/workflows/stress.yml` is the
only thing that applies this root, on manual dispatch from `main`.

- **Own everything.** Its own Railway project (never staging, production or the demo), its own
  state schema (`stress`), its own Clerk application `gitfacet-stress` (development instance,
  `bootstrap/clerk-instances.json`) and its own GitHub environment `stress`.
- **Nothing between runs.** `active = false` keeps only the empty project, the Clerk OAuth client,
  JWT template and test accounts, none of which costs anything. A run applies `active = true` (one
  gateway, 4 GiB, 4 vCPU, `https://gitfacet-stress-gateway.up.railway.app`), then `active =
  false` in a step that runs even when the suite fails or the run is cancelled, after
  `scripts/stress-teardown-guard.sh` checked that the plan only removes the gateway and its
  address. No workflow runs `tofu destroy`; the project has `prevent_destroy`.
- **Synthetic data only.** Test accounts are `<identity>@stress.gitfacet.test`; the repository
  `gitfacet/stress-fixture` is force-reset at the start of each run.
- **Results.** `results.md` and `measures.tsv` are uploaded as the `stress-<profile>` artifact and
  shown in the job summary, with the commit and image digest.

**One-time setup**:

1. Clerk application: the `stress` entry of `bootstrap/clerk-instances.json` is enabled; run
   `bash infra/bootstrap/clerk-instance.sh apply stress` (logged-in `clerk` tool or
   `CLERK_PLATFORM_API_KEY`, and `gh` with admin rights on the repository). It creates
   `gitfacet-stress` with a development instance. Before writing any keys, the script creates the
   GitHub environment `stress` and restricts deployments to `main`. It stops if GitHub rejects that
   policy. It then writes the Clerk secrets and `OIDC_ISSUER`.
2. Synthetic repository: `gh repo create gitfacet/stress-fixture --private`.
3. Its token: a fine-grained personal access token limited to `gitfacet/stress-fixture`, with
   Contents read and write (GitHub has no API to create one: in a browser), stored with
   `gh secret set STRESS_FIXTURE_TOKEN --env stress -R gitfacet/gitfacet` (value on standard
   input).
4. First run: `gh workflow run stress.yml --ref main -f profile=small`, then `-f profile=large`.

`RAILWAY_API_TOKEN`, `GHCR_PULL_TOKEN` and `GHCR_PULL_USERNAME` are the repository-level values
already used by the demo; the `stress` state schema is created by the first `tofu init`.
