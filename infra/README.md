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
| `CLERK_DNS_RECORDS` (env variable) / `DEMO_CLERK_DNS_RECORDS` | `TF_VAR_clerk_dns_records` |
| `OIDC_ISSUER` (env variable) / `DEMO_OIDC_ISSUER` | `TF_VAR_oidc_issuer` |
| `CLOUDFLARE_API_TOKEN` (secret) | `TF_VAR_cloudflare_api_token` (Cloudflare provider; token scoped to the `gitfacet.com` zone) |
| `CLOUDFLARE_ZONE_ID` (repository variable) | `TF_VAR_cloudflare_zone_id` |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (GitHub provider); absent → `TF_VAR_manage_github=false` |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` (variable) | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |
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
| `gitfacet.com` | Unified Next.js web application (`web/`) | Railway CNAME on `@`, DNS only, with CNAME flattening | `envs/prod` |
| `www.gitfacet.com` | 301 to `https://gitfacet.com`, path and query string kept | Proxied `AAAA 100::` placeholder plus a Single Redirect rule | `envs/prod` (`modules/site-edge`) |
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
- **The unified web apex is DNS only.** Railway issues the certificate for `gitfacet.com`; Cloudflare
  apex CNAME flattening publishes the Railway target while the edge handles the `www` redirect.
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

### Cutover from legacy Cloudflare Pages `gitfacet-site`

Immediately before the first production apply, manually delete the legacy Cloudflare Pages project
`gitfacet-site` and remove its `@`, `www`, and `www_redirect` ruleset entries from the zone. The
production root then creates the Railway DNS records and the `www` redirect managed by
`modules/site-edge`.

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
for r in infra/envs/oss-demo infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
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

### First deployment and the OIDC issuer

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
  deployments and logs, never for variables, and never fails the job.
- **A failed first deployment is updated on the next run, not replaced.** `lachieh/railway` saves
  a new service in the state before waiting for its first deployment, so when that deployment
  fails OpenTofu marks the service tainted. Replacing it would fail at plan ("Railway resource
  already exists"), so before each apply `infra/scripts/untaint-railway-services.sh` untaints
  tainted `railway_service` resources. The apply then updates the service in place and waits for
  its new deployment. If nothing changed since the failed run, the apply starts no deployment: fix
  the cause (image or variables) first.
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
2. **Clerk test tenants.** The staging apply creates the two test organizations and their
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
production runs unless **both** `e2e-staging` succeeded in the same run (skipped does not count)
**and** the repository variable `PROD_INFRA_ENABLED` is `true`; `rollback-production` also
requires the variable. `infra-ci` reads the same variable to allow the prod plan, so a single switch
says "production is managed". A manual `cd-saas` dispatch with `target: production` deploys
nothing, since that run has no E2E. `deploy-production` first checks that the commit is still the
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
