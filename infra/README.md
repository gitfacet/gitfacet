# `infra/` — Declarative Infrastructure for GitFacet

OpenTofu describes everything running outside application code: Railway projects, Cloudflare DNS,
GitHub environments and rulesets. Nothing is applied from a developer laptop:
real changes go through the `infra-ci.yml` (apex bridge and read-only inventory) and `cd-saas.yml` (SaaS) workflows.

Design docs: [`docs/design/infra-iac-cicd-blueprint.md`](../docs/design/infra-iac-cicd-blueprint.md)
(master blueprint), [`docs/design/opus-infra-package.md`](../docs/design/opus-infra-package.md)
(specification), and [`docs/design/wave2-reconciliation.md`](../docs/design/wave2-reconciliation.md)
(reconciliation decisions — authoritative in case of discrepancy).

PostgreSQL backup and recovery operations: [`docs/runbooks/postgres-backup-restore.md`](../docs/runbooks/postgres-backup-restore.md).

Emergency exception: when `cd-saas.yml` cannot be used, `scripts/break-glass-redeploy.sh` puts exact
image digests back into service from an operator's machine (dry run by default):
[`docs/runbooks/break-glass-redeploy.md`](../docs/runbooks/break-glass-redeploy.md).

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
| `modules/github` | GitHub Actions environment, its variables and secrets, `main` ruleset |
| `envs/oss-demo` | Open-source demo `gitfacet-oss-demo` (`demo.gitfacet.com`) |
| `envs/apex-bridge` | Public apex `gitfacet.com`: switch between Cloudflare Pages and the production web service, `www` redirect and zone settings (§4) |
| `envs/staging`, `envs/prod` | SaaS staging (`gitfacet-saas`) and production (`gitfacet-saas-prod`) |
| `envs/stress` | Load-test environment `gitfacet-stress`: ephemeral OIDC service and gateway during a `stress.yml` run (§9) |
| `scripts/` | Railway and authentication checks that providers do not support natively |
| `github-app/` | GitHub App manifests and creation scripts |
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
| `BETTER_AUTH_API_KEY` (environment secret, optional with Resend) | `TF_VAR_better_auth_api_key` → `BETTER_AUTH_API_KEY` of `web` (Better Auth Infrastructure: dashboard, and email when Resend is off) |
| `RESEND_API_KEY` (environment secret, one key per environment) | `TF_VAR_resend_api_key` → `SMTP_PASSWORD` of `web` (Resend SMTP relay), plus `EMAIL_FROM` = `GitFacet <no-reply@gitfacet.com>` (production) or `GitFacet Staging <no-reply@gitfacet.com>` (staging) |
| `RESEND_DKIM_PUBLIC_KEY` / `RESEND_REGION` (production environment variables) | `TF_VAR_resend_dkim_public_key` / `TF_VAR_resend_region` (default `eu-west-1`) → Resend DNS records in Cloudflare (`modules/resend`, production only) |
| `GOOGLE_CLIENT_ID` (environment variable) / `GOOGLE_CLIENT_SECRET` (environment secret) | `TF_VAR_google_client_id` / `TF_VAR_google_client_secret` |
| `GH_OAUTH_CLIENT_ID` (environment variable) / `GH_OAUTH_CLIENT_SECRET` (environment secret; GitHub Actions forbids names starting with `GITHUB_`) | `TF_VAR_github_oauth_client_id` / `TF_VAR_github_oauth_client_secret` → `GITHUB_OAUTH_CLIENT_ID` / `GITHUB_OAUTH_CLIENT_SECRET` of `web` |
| `SLACK_BOT_TOKEN` (environment secret, optional) | `TF_VAR_slack_bot_token` → `SLACK_BOT_TOKEN` of `web` (posts "request access" submissions and new accounts waiting for approval to Slack) |
| `GITFACET_ADMIN_ORG_ID` (environment variable, optional) | `TF_VAR_gitfacet_admin_org_id` → `GITFACET_ADMIN_ORG_ID` of `web` (GitFacet's own workspace: its admins run `/admin`) |
| `CLOUDFLARE_API_TOKEN` (secret) | `TF_VAR_cloudflare_api_token` (Cloudflare provider; token scoped to the `gitfacet.com` zone) |
| `CLOUDFLARE_ZONE_ID` (repository variable) | `TF_VAR_cloudflare_zone_id` |
| `CLOUDFLARE_ACCOUNT_ID` (repository variable) | `TF_VAR_cloudflare_account_id`, set directly by `infra-ci.yml` (`envs/apex-bridge` only) |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (GitHub provider); absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
| `DEMO_GITHUB_TOKEN` (legacy) | Retained only for the frozen demo state until the separate decommissioning procedure |
| `GH_APP_ID`, `GH_APP_SLUG`, `…_PRIVATE_KEY`, `…_WEBHOOK_SECRET`, `…_CLIENT_ID`, `…_CLIENT_SECRET` (environment secrets; GitHub Actions forbids secret names starting with `GITHUB_`) | `TF_VAR_github_app` (JSON object) |
| `GH_CI_APP_ID`, `GH_CI_APP_PRIVATE_KEY`, `GH_CI_APP_CLIENT_ID`, `GH_CI_APP_CLIENT_SECRET` (environment secrets) | Sensitive `TF_VAR_github_ci_app` object → corresponding `GITHUB_CI_APP_*` secrets on `web` |
| `GH_CI_APP_SLUG` (environment variable) | `TF_VAR_github_ci_app.slug` → public `GITHUB_CI_APP_SLUG` on `web` |
| `GH_CI_MODE`, `GH_CI_OIDC_AUDIENCE` (optional environment variables) | App activation switch → `GITHUB_CI_MODE=github` when enabled, `TF_VAR_github_ci_oidc_audience` → `GITHUB_CI_OIDC_AUDIENCE` if set |
| `CI_JOB_OIDC_PRIVATE_KEY` (optional environment secret) | `TF_VAR_ci_job_oidc_private_key` → `CI_JOB_OIDC_PRIVATE_KEY` of `web` |
| `FLY_API_TOKEN` (optional environment secret), `FLY_CI_ORG`, `FLY_CI_RUNNER_IMAGE`, `FLY_CI_REGION`, `FLY_CI_OIDC_AUDIENCE`, `FLY_CI_MODE` (optional environment variables) | `TF_VAR_fly_*` → the same names on `web`, only when managed CI is complete |
| `GH_STORAGE_MODE`, `GH_STORAGE_ORG`, `GH_STORAGE_INSTALLATION_ID`, `GH_STORAGE_POOL`, `GH_STORAGE_MUTATION_CONCURRENCY`, `GH_STORAGE_MUTATION_MIN_INTERVAL_MS`, `GH_STORAGE_MAX_RETRIES` (environment variables) | `TF_VAR_github_storage_*` → the corresponding `GITHUB_STORAGE_*` variables of `web` |
| `GH_STORAGE_APP_ID`, `GH_STORAGE_APP_PRIVATE_KEY` (environment secrets) | `TF_VAR_github_storage_app_id` / `TF_VAR_github_storage_app_private_key` → `GITHUB_STORAGE_APP_ID` / `GITHUB_STORAGE_APP_PRIVATE_KEY` of `web` |

`infra/github-app/create-app.sh <staging|production>` creates the main GitHub App and writes the six
`GH_APP_*` secrets. It does not open a browser: it prints `http://127.0.0.1:8765/` and waits up to 10 minutes
(override with `GITHUB_APP_LISTEN_TIMEOUT`, in seconds) for the "Create GitHub App" click. Right
after GitHub returns the one-time credentials, it saves the raw response to
`${XDG_STATE_HOME:-~/.local/state}/gitfacet/github-app-<env>.json` (mode 600) before writing
any secret, and deletes that file once all six secrets are written. If a secret write fails, rerun
with `--from-file <that path>` to retry without creating a new App. GitHub App names are globally
unique: delete an earlier App with the same name first, or set `GITHUB_APP_NAME`.

Repository variables read by workflows: `SAAS_CD_ENABLED` (`cd-saas` feature switch),
`STAGING_E2E_ENABLED` (runs the two-tenant E2E in `cd-saas`), `STAGING_E2E_TENANTS_ENABLED`
(legacy staging E2E switch), `PROD_INFRA_ENABLED`
(allows the prod plan in `infra-ci` and the production jobs of `cd-saas`, see §7),
`GATEWAY_SAAS_DOCKERFILE` (SaaS gateway Dockerfile), `DEMO_GITHUB_REPO` (repository served by the
demo, decision D5), The repository membership is controlled by `.org/users.yaml`.

### GitHub CI App

Run `infra/github-app/create-app.sh staging --ci` for staging and
`infra/github-app/create-app.sh production --ci` for production. For each, open the printed
local URL and click **Create GitHub App**. The public CI App can be installed on customer
organizations. The helper uses a separate `github-ci-app-<env>.json` recovery file in the
same state directory as the main App. If a write fails, retry with `--ci --from-file <path>`.

Rerun `cd-saas`, then [connect the organization](../docs/ci-byo-runners.md#connect-a-workspace)
in **Workspace Settings → CI runners**. Initial activation adds new secret names and needs
no version bump. When rotating an existing secret, update it in that GitHub environment,
bump `secrets_version` in the matching staging or prod root and rerun `cd-saas`.

Leave `GH_CI_MODE` empty or set it to `github` for automatic activation when all four secrets
and the slug are present. A partial set produces a warning and omits all CI settings.
To switch off, set `GH_CI_MODE=disabled` and rerun `cd-saas`. Other modes fail validation.
Without the App, the Railway plan stays unchanged.

### Managed CI and external runner pools

Both need `CI_JOB_OIDC_PRIVATE_KEY`, the key that signs the identity of each job. The
[runner guide](../docs/ci-byo-runners.md#job-identity) gives the command that creates it.
External runner pools need nothing else.

Managed CI on Fly Machines also needs `FLY_API_TOKEN`, `FLY_CI_ORG` and `FLY_CI_RUNNER_IMAGE`. It
stays off, with a warning, until all four are set. `FLY_CI_MODE=disabled` switches it off.
To replace a secret that is already deployed, update it, bump `secrets_version` and rerun `cd-saas`.

### Managed GitHub Storage App

Create the private storage App and write its ID, private key, and slug to a GitHub Environment with
`infra/github-app/create-storage-app.sh <staging|production>`. The command prints a local browser
URL for the one-time GitHub App creation. It saves the conversion response outside the repository
with mode 600 before writing secrets. If a write fails, retry with the printed `--from-file` command.
Install the App on the storage organization using the printed installation URL, then synchronize
the installation ID and storage variables with:

```bash
bash infra/github-app/create-storage-app.sh staging --sync-installation
bash infra/github-app/create-storage-app.sh production --sync-installation
```

Use `--org <storage-org>` when the organization differs from the defaults. The helper uses
`gitfacet-repos-staging` for staging and `gitfacet-repos` for production. The storage App is private,
has administration and contents write permissions, and has no webhook or OAuth events.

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
| `staging.gitfacet.com`, `git-staging.gitfacet.com` | Pre-production | CNAME, DNS only | `envs/staging` |

- **CNAME flattening.** Cloudflare accepts a CNAME on the zone apex `@` and answers it with the
  target's addresses, so the apex can point at another name like any subdomain.
- **DNS only (`proxied = false`) by default.** Railway then sees the real requests, issues and
  renews the TLS certificate itself (ACME), and `git push` / `git clone` on `git.*` and `demo.*`
  avoid the 100 MB request body limit of the Cloudflare Free proxy.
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

`envs/oss-demo` describes the frozen `gitfacet-oss-demo` workspace and `demo.gitfacet.com`. It
continues to serve its last deployed `ghcr.io/gitfacet/gitfacet-gateway-oss` image. CI no longer
builds, plans, or deploys this root. The GHCR package remains in use by the stress workflow.

### 5.1 Decommissioning procedure (separate approved change)

After the owner approves a separate pull request, the decommissioning job must:

1. Remove `prevent_destroy` in `infra/envs/oss-demo` and add a one-off manually approved CI job.
2. Run `tofu state list` and verify that `module.github` and the `main-protection` ruleset are not
   in this root's state. Remove them from the plan first if they are present.
3. Review `tofu plan -destroy`. It may contain only the Railway project, service, custom domain,
   and the two Cloudflare DNS records for `demo.gitfacet.com`. Then destroy those resources.
4. Remove the root, its static checks, and the `DEMO_GITHUB_REPO` variable.
5. Keep the `gitfacet-gateway-oss` GHCR package.

The Railway command-line tool is no longer used. The old secrets `RAILWAY_TOKEN`,
`RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` and `RAILWAY_PROJECT_ID` are read by no workflow.
Remove them and the old `gitfacet-demo` project only through the approved decommissioning change.

Read-only inventory of the workspace covers projects, services, image or repository sources,
Railway and custom domains, latest deployments, and volumes. It never reads variables. Run
`infra-ci` manually with `inventory: true` (`scripts/railway-inventory.sh`) to place the tables in
the job summary.

## 6. Local Checks

```bash
tofu fmt -check -recursive infra
for r in infra/envs/oss-demo infra/envs/apex-bridge infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
  tofu -chdir="$r" init -backend=false -input=false && tofu -chdir="$r" validate
done
bash infra/tests/dry-run.sh          # fake Railway and Cloudflare DNS/edge; no secret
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
`0005_better_auth.sql`. There is no provider-specific DNS bootstrap: the gateway's
`/ready` check passes once the `web` service of the same apply answers.

Set in each GitHub environment (`staging` and `production`), never at repository level:

- `BETTER_AUTH_SECRET` (secret): `openssl rand -base64 32`, a different value per environment. It
  signs sessions and encrypts the signing keys stored in Postgres: rotating it signs everyone out
  and makes the stored keys unreadable.
- Email, at least one of:
  - `RESEND_API_KEY` (secret, preferred): a Resend API key with sending access, one per
    environment. The web app sends sign-in codes, email verification and invitations through
    `smtp.resend.com` with it, as `GitFacet <no-reply@gitfacet.com>` (production) or
    `GitFacet Staging <no-reply@gitfacet.com>` (staging). In production it requires
    `RESEND_DKIM_PUBLIC_KEY` (see "Resend" below).
  - `BETTER_AUTH_API_KEY` (secret): from the Better Auth dashboard. Also turns on the dashboard and
    audit logs; used for email only when `RESEND_API_KEY` is not set.
  Production refuses to start an email flow with neither. Without `RESEND_API_KEY` the check
  only warns: Better Auth Infrastructure sends no email on its free plan.
- `RESEND_DKIM_PUBLIC_KEY` (variable, production only): the DKIM TXT value Resend shows for
  `gitfacet.com`. `RESEND_REGION` (variable, optional): the domain's Resend region, default
  `eu-west-1`, the only region `modules/resend` knows.
- `GOOGLE_CLIENT_ID` (variable) and `GOOGLE_CLIENT_SECRET` (secret), optional: a Google OAuth web
  client with redirect URI `https://<web domain>/api/auth/callback/google`.
- `GH_OAUTH_CLIENT_ID` (variable) and `GH_OAUTH_CLIENT_SECRET` (secret), optional: a GitHub OAuth
  App (separate from the GitHub App) with callback URL `https://<web domain>/api/auth/callback/github`.
- `SLACK_BOT_TOKEN` (secret), optional: a Slack bot token (`xoxb-…`, scope `chat:write`, bot
  invited to the channel). The "Request access" form on the website posts each submission to
  channel `C0CU24RH2P2` (override with the web variable `REQUEST_ACCESS_SLACK_CHANNEL`), and so
  does each new account waiting for approval. Without it the form answers with an error, and new
  accounts only show in `/admin`.
- `GITFACET_ADMIN_ORG_ID` (variable), optional: the organization id (`org_…`) of GitFacet's own
  workspace. Anyone may create an account, but creating a workspace takes an approval during the
  beta: the owners and admins of that workspace (verified emails) are the GitFacet admins. They
  open `/admin` to approve accounts and enroll clients; an enrollment lets one email create one
  workspace. Pinned by id, never by slug: a workspace admin can rename
  a slug, and another tenant could then take the old one. Add or remove GitFacet admins from that
  workspace's own team settings. Bootstrap a new environment with
  `node web/scripts/enroll.mjs <email>` (see that script).

### Resend

One sending domain, `gitfacet.com`, registered once in Resend (region `eu-west-1`). Production
owns its DNS records; staging sends from the same domain with its own API key and the sender
`GitFacet Staging <no-reply@gitfacet.com>`, and publishes nothing (Resend's free plan allows one
domain, and two states must never manage the same DNS name). Resend has no maintained OpenTofu
provider, so the domain itself is added in Resend; OpenTofu owns its DNS records:

1. In Resend, Domains → Add domain: `gitfacet.com`, region `eu-west-1` (`RESEND_REGION`).
2. Copy the TXT value of `resend._domainkey` (starts with `p=`) into the variable
   `RESEND_DKIM_PUBLIC_KEY` of the `production` environment. Do not add the
   records by hand in Cloudflare.
3. For each environment, create an API key with "Sending access", restricted to that domain
   (`resend api-keys create --name <env> --permission sending_access --domain-id <id>`), and store
   it as the secret `RESEND_API_KEY` of `staging` or `production`. Bump `secrets_version` of that
   root in the same change: Railway secrets are
   write-only and are only re-sent on a bump.
4. Deploy. `envs/prod` publishes, relative to the zone and DNS only (not proxied):
   `resend._domainkey` (TXT, DKIM) and `_dmarc` (TXT) in `module.dns`, then `send` (CNAME `send.forge.rmta.net`) and
   `rsend` (CNAME `rsend-euw1.forge.rmta.net`) in `module.dns_resend`. A CNAME must be alone on its
   name and Cloudflare refuses to create one while another record exists there, so
   `module.dns_resend` depends on `module.dns`: records that sat on `send` before (the MX and TXT of
   the first version of `modules/resend`) are deleted first, in the same apply.
5. Start the verification in Resend (Verify, or `resend domains verify <id>`), then wait for
   `resend domains get <id>` to show every record verified. Until then Resend refuses mail from the
   domain, and the web app logs each refusal.

Before each apply, `cd-saas` checks that Resend accepts the environment's `RESEND_API_KEY`
(`AUTH_CHECK_LIVE=1`): an SMTP login on `smtp.resend.com`, which a key restricted to sending
passes, followed by NOOP, so no message is sent. A refused login fails the deploy; an unreachable
relay is only a warning. The web app logs every email it could not send (`[email] email not sent:
…`, with the reason, the recipient masked and never the code), whether Resend or Better Auth
Infrastructure refused it, and never falls back from a Resend failure to Better Auth.

`envs/prod` also publishes `_dmarc` (TXT `v=DMARC1; p=none;`) with the DKIM record, only when Resend
is configured. `p=none` only observes: it asks mailbox providers not to act on mail that fails the
check, and can be tightened later. A second `_dmarc` record on the name invalidates both, so keep
this the only one.

Both roots also give the gateway `GITFACET_TOKEN_ENDPOINT` (`https://<web domain>/api/oauth/token`),
which `gfct` reads from discovery to sign service accounts in.

`infra/scripts/assert-auth-config.sh` checks the values above before every apply. Staging and production
use only the Better Auth resources. The demo uses the production Better Auth issuer, and the
stress environment creates its own ephemeral OIDC issuer for each load run.

Before setting `STAGING_E2E_ENABLED=true`, define the `staging` environment secret
`E2E_CLIENT_CREDENTIALS` as JSON
`{"tenant-a": {"id": "gfc_...", "secret": "gfcs_...", "machine_id": "mch_..."}, "tenant-b": {...}}`
for two service accounts registered in the staging web app on `gitfacet/e2e-tenant-a` and
`gitfacet/e2e-tenant-b`.

### Open-source demo and stress issuers

The open-source demo uses the production Better Auth issuer at
`https://gitfacet.com/api/auth`, with audience `gfct` and token endpoint
`https://gitfacet.com/api/oauth/token`. Its OpenTofu root contains only the Railway, Cloudflare,
and GitHub resources needed for the demo.

The stress root uses an ephemeral OIDC issuer. Each `stress.yml` run creates an RSA-2048 key in the
runner's temporary directory, publishes only its public JWKS through the temporary OIDC service,
and signs one-hour RS256 tokens locally. The service exposes `/healthz`, OIDC discovery and
`/jwks.json`, then the guarded inactive plan removes both it and the gateway. No identity or key
leaves the runner except the public JWKS sent to Railway.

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
its own Railway project, `gitfacet-stress`, together with an ephemeral OIDC service. The gateway
fronts the synthetic repository generated by `tests/e2e/load/gen-repo.py`. The workflow runs
`tests/e2e/load/remote.sh` from the GitHub runner and turns both services off again. Only
`.github/workflows/stress.yml` applies this root, on manual dispatch from `main`.

- **Own everything.** The root owns its Railway project and `stress` state schema. The project has
  `prevent_destroy = true`, and the root contains no hosted identity-provider resources.
- **Nothing between runs.** `active = false` keeps only the empty protected project. A run creates
  the OIDC service at `gitfacet-stress-oidc.up.railway.app` and the gateway at
  `gitfacet-stress-gateway.up.railway.app` with 4 GiB and 4 vCPU. The final inactive plan is
  accepted only when it removes those four service/domain resources. No workflow runs `tofu destroy`.
- **Ephemeral OIDC.** The runner generates a fresh RSA-2048 key and `kid` for every run. The
  public JWKS is sent as `TF_VAR_oidc_jwks_json`, while the private key stays at
  `$RUNNER_TEMP/stress-oidc.pem` with mode 600. `remote.sh` signs one-hour RS256 JWTs with claims
  `iss`, `aud`, `sub`, `email`, `email_verified`, `iat` and `exp`.
- **Synthetic data only.** `.org/users.yaml` contains deterministic `user_<id>` subjects and
  verified addresses at `stress.gitfacet.test`. The repository `gitfacet/stress-fixture` is
  force-reset at the start of every run.
- **Results.** `results.md` and `measures.tsv` are uploaded as the `stress-<profile>` artifact and
  shown in the job summary with the commit and image digest.

**One-time setup**

1. Create the private repository with `gh repo create gitfacet/stress-fixture --private`.
2. Create a fine-grained token limited to that repository with Contents read and write, then save
   it as `STRESS_FIXTURE_TOKEN` in the `stress` GitHub environment.
3. Ensure the repository-level `RAILWAY_API_TOKEN`, `GHCR_PULL_TOKEN` and `GHCR_PULL_USERNAME`
   values are available.
4. Start a run with `gh workflow run stress.yml --ref main -f profile=small`, then use
   `-f profile=large` for the full dataset.
