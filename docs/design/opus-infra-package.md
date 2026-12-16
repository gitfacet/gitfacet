# Specification — `Opus-Infra` package (wave 2)

This document says what to create, what to modify, in which order, and how to prove that it is
done. The reasons for each choice are in
[`infra-iac-cicd-blueprint.md`](infra-iac-cicd-blueprint.md), cited here as "master plan";
the `§n` references point to its sections.

Vocabulary: **OpenTofu** (`tofu`) is the declarative infrastructure tool; a **root**
is an `infra/envs/<name>/` folder applied in one block; a **digest** is the `sha256:…`
identifier of a Docker image.

## 1. Package rules

1. Apply nothing to the real services from a workstation: any real creation goes through
   the workflows. The package is proven by the commands of §10 and by the dry run of §9.
2. Never display, log or write into a versioned file the value of a secret.
   The scripts mask what they read (`::add-mask::` under GitHub Actions).
3. Never relax a rule of `tests/ci/verify-dist-and-workflows.sh`: rules are only added.
4. `cd-dist.yml` and `ci.yml` do not change, except for the addition of check steps given in §8.
5. Each sub-package (A to E) is a separate pull request, in order. A and C are
   independent and can progress in parallel; B depends on A and C; D and E depend on A.
6. Shell scripts start with `set -euo pipefail`, pass `shellcheck` without a global
   exception, and accept a secret only through an environment variable, never as an argument.

## 2. Tools and versions

| Tool | Version | Where it is pinned |
|---|---|---|
| OpenTofu | `1.13.11` | `infra/versions.tofu.env` (`OPENTOFU_VERSION`), read by the workflows |
| Trivy (configuration analysis) | latest stable version at the date of the package, pinned | `infra/versions.tofu.env` (`TRIVY_VERSION`) |
| `lachieh/railway` | `= 0.1.0` | `versions.tf` of the modules and roots |
| `terraform-community-providers/railway` | `~> 0.6.3`, local name `railwayc` | same |
| `buildwithdeck/clerk` | `~> 0.7.3` | same |
| `Mastercard/restapi` | `~> 3.0.0` | same |
| `integrations/github` | `~> 6.13` | same |
| `hashicorp/random` | `~> 3.9` | same |
| Rust | the one of `ci.yml` (`RUST_TOOLCHAIN`) | `ci.yml` |

Each root versions its lock file, produced by
`tofu providers lock -platform=linux_amd64 -platform=darwin_arm64`.

## 3. Tree: to create (C) and to modify (M)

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
   infra/github-app/manifest.json            (exists, do not modify)
C  infra/tests/mock-apis.py
C  infra/tests/dns-fixture/main.tf
C  infra/tests/dry-run.sh

C  .github/workflows/cd-e2e-live.yml
C  .github/workflows/infra-ci.yml
C  .github/workflows/cd-saas.yml
M  .github/workflows/cd-railway.yml
M  .github/workflows/ci.yml                  (one step added, §8)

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

No `*.tfvars` file containing a real value is versioned: the non-secret values
have a default value in `variables.tf`, the secrets come from `TF_VAR_*`.

## 4. Sub-package A — `infra/` foundation

### 4.1 `infra/scripts/railway-gql.sh`

Shared function (file to include through `source`). `railway_gql '<query>' '<JSON variables>'`:

- sends to `${RAILWAY_GRAPHQL_ENDPOINT:-https://backboard.railway.com/graphql/v2}` with
  `Authorization: Bearer $RAILWAY_API_TOKEN`;
- fails if the HTTP code is not 200 **or** if the response contains `errors` (the API answers 200
  even on error); then writes the error message, never the query nor the token;
- retries three times, with increasing wait, on 429 and 5xx.

### 4.2 `infra/bootstrap/create-tfstate-db.sh`

Full specification in §3.3 of the master plan. Interface:

```text
create-tfstate-db.sh [--print-only] [--print]
  RAILWAY_API_TOKEN          mandatory
  RAILWAY_WORKSPACE_ID       default 0bd3c23c-5f19-401e-9671-801c378e8e30
  TFSTATE_PROJECT_NAME       default gitfacet-tfstate
  RAILWAY_GRAPHQL_ENDPOINT   default Railway API
  TFSTATE_SKIP_WAIT=1        never wait for the database (dry run)
  TFSTATE_WAIT=1             wait even when nothing was created (manual recovery)
  TFSTATE_PSQL               psql binary used for the wait, default psql
  TFSTATE_DOCKER             docker binary for the wait when psql is missing, default docker
  TFSTATE_CLIENT_IMAGE       psql image for that container, default postgres:17-alpine pinned by digest
```

Waiting: the script polls `psql … select 1` for up to 5 minutes only when the run created or first
deployed something (or `TFSTATE_WAIT=1`). An existing database is not polled: the next step's
`tofu init` on the pg backend connects to it. Exit codes: 3 (`--print-only`, database missing),
4 (inconsistent Railway state), 5 (no answer after 5 minutes, last probe error printed), 6 (a wait is
needed and neither psql nor docker is installed). Without psql, the wait runs psql in a throwaway
container; the password travels in PG* environment variables, never on a command line.

Verifiable requirements:

1. Two successive runs: the second sends no mutation and returns the same address.
2. `--print-only` on a space without a project: exit code 3 and message "base d'état
   absente : lancer le script sans --print-only" ("state database missing: run the script without --print-only").
3. The password is generated only at the creation of the service; afterwards it is read back.
4. Under GitHub Actions: `::add-mask::` of the password and of the full address **before**
   any other output, then writing of `PG_CONN_STR=…` into `$GITHUB_ENV`.
5. Outside GitHub Actions, nothing is displayed without `--print`.

Point to confirm at the first real run: the exact name of Railway's Postgres image
(`ghcr.io/railwayapp-templates/postgres-ssl:17`). If it has changed, take the image of the official
Railway Postgres template and note it in `infra/README.md`.

### 4.3 `infra/scripts/tofu-env.sh`

To include through `source` before any `tofu`. Exports, from the secrets present:
`TF_VAR_railway_token`, `CLERK_API_KEY`, `TF_VAR_clerk_secret_key`, `TF_VAR_godaddy_api_token`,
`GITHUB_TOKEN` (from `INFRA_GITHUB_TOKEN`), `TF_VAR_ghcr_pull_token`,
`TF_VAR_ghcr_pull_username`, `TF_VAR_github_app` (JSON object built with `jq` from the five
secrets of the App), `TF_IN_AUTOMATION=1`, `TF_INPUT=0`. If `INFRA_GITHUB_TOKEN` is empty:
`TF_VAR_manage_github=false`. Never defines `RAILWAY_TOKEN`.

### 4.4 Modules

Reference code and tables of inputs and outputs: master plan §6.2 (`railway`), §6.3
(`dns`), §6.4 (`clerk`), §6.5 (`github`). Mandatory additions:

**`modules/railway/versions.tf`** — two Railway providers under two names:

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

**`modules/railway/outputs.tf`**:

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

**`modules/dns/versions.tf`**:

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

**`modules/dns/variables.tf`** — the two validations:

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
    error_message = "GoDaddy v3 refuses a CNAME at the root of the zone (name = \"@\"): see decision D1 of the master plan."
  }
  validation {
    condition     = alltrue([for r in values(var.records) : r.ttl >= 600 && r.ttl <= 86400])
    error_message = "GoDaddy v3 requires 600 <= ttl <= 86400."
  }
}
```

**`modules/clerk/main.tf`** — the complement of the OAuth client:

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

The script reads `CLERK_API_KEY` from the environment of the `tofu` process; the key therefore appears
neither in the configuration nor in the state.

### 4.5 Clerk and GoDaddy scripts

**`clerk-oauth-app-ensure.sh`** — inputs `CLERK_API_KEY`, `OAUTH_APPLICATION_ID`,
`REDIRECT_URI`, `CLERK_API_URL` (default `https://api.clerk.com`).

1. `GET /v1/oauth_applications/{id}`.
2. If `pkce_required` is false or if `redirect_uris` is not exactly `[REDIRECT_URI]`:
   `PATCH` with these two fields.
3. Read back; exit code 1 if one of the two fields does not have the expected value, or if
   `public` is false.

**`godaddy-dns-audit.sh <zone>`** — read only, input `GODADDY_API_TOKEN`,
`GODADDY_API_URL` (default `https://api.godaddy.com/v3/domains`). Goes through all the pages
(`pageSize=100`), displays a table `name / type / value / duration / recordId`, and exits with
code 2 if it finds a record on a name that the roots want to create (`@`, `www`,
`git`, `staging`, `git-staging`, `demo`, `clerk`, `accounts`), with the `tofu import` command
ready to copy.

**`railway-ids.sh <project> <environment> <service>`** — displays three lines
`RAILWAY_PROJECT_ID=…`, `RAILWAY_ENVIRONMENT_ID=…`, `RAILWAY_SERVICE_ID=…` (adds them to
`$GITHUB_ENV` under Actions). Search by exact name in the workspace; code 4 if a
name cannot be found or is duplicated.

**`railway-domain-status.sh <project> <environment> <service> <domain> [--wait <seconds>]`** —
displays for each record requested by Railway: name, type (`recordType`), expected
value, seen value, state; then the verification state and that of the certificate. With `--wait`,
queries again every 30 s until "verified" and valid certificate, otherwise code 5.

### 4.6 Validation of sub-package A

Commands 1 to 4 and 7 of §10. No secret is needed.

## 5. Sub-package B — open source demo

Depends on A and C. Specification: master plan §4.

### 5.1 `infra/envs/oss-demo/`

`backend.tf`: `backend "pg" { schema_name = "oss_demo" }`.

`providers.tf`: `railway` and `railwayc` with `token = var.railway_token`; `clerk {}`;
`github { owner = var.github_owner }`; `restapi` alias `godaddy` (block of §6.3).

`variables.tf`:

| Variable | Default |
|---|---|
| `railway_token`, `godaddy_api_token` | none (secrets) |
| `workspace_id` | `0bd3c23c-5f19-401e-9671-801c378e8e30` |
| `zone` | `gitfacet.com` |
| `demo_domain` | `demo.gitfacet.com` |
| `demo_github_repo` | none: to provide (decision D5) |
| `oidc_issuer` | `https://glorious-leech-9328.clerk.accounts.dev` |
| `github_owner`, `github_repository` | `eltonio450`, `git-acl` |
| `manage_github` | `true` |

`main.tf`: the resources of table §4.1. The service:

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

No `wait_for_deployment`: this service has nothing to deploy as long as `railway up` has not
run. The domain and the DNS do not use the `railway` module (reserved for the SaaS): one
`railway_custom_domain` resource (provider `railwayc`) and one call to the `dns` module.

`outputs.tf`: `project_id`, `environment_id`, `service_id`, `gfct_client_id`, `public_url`,
`dns_records`.

### 5.2 `cd-railway.yml` (modification)

Target state:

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

Steps of the `deploy` job (condition: manual launch or successful `cd-e2e-live`):

1. `actions/checkout` at the tested commit.
2. Launch by `workflow_run`: `actions/download-artifact` of `dist-release` with
   `run-id: ${{ github.event.workflow_run.id }}` into `dist/release`. Manual launch:
   `./dist/assemble.sh dist/release`.
3. If `secrets.RAILWAY_API_TOKEN` is empty: announcement, ends in success.
4. `infra/scripts/railway-ids.sh gitfacet-oss-demo production gateway`.
5. `npm i -g @railway/cli`, then
   `railway up --ci --path-as-root --project "$RAILWAY_PROJECT_ID" --environment "$RAILWAY_ENVIRONMENT_ID" --service "$RAILWAY_SERVICE_ID" --message "<short sha>" dist/release`,
   with the token exported under the name `RAILWAY_API_TOKEN` only.
6. `bash tests/e2e/smoke-deployed.sh https://demo.gitfacet.com`.

Point to confirm at the first run: that `railway up` accepts a workspace token
passed through `RAILWAY_API_TOKEN`. Fallback already planned in the workflow (conditional step,
disabled by default by the repository variable `RAILWAY_UP_USE_PROJECT_TOKEN`): create a project
token on the fly through the `projectTokenCreate` mutation, mask it, and export it as
`RAILWAY_TOKEN` for the `railway up` step only.

### 5.3 `tests/e2e/smoke-deployed.sh <address> [<expected issuer>] [<expected client>]`

Without a secret. Up to 10 minutes of retries (the DNS and the certificate may be slow):

1. `GET /healthz` and `GET /ready`: 200.
2. `GET /.well-known/oauth-protected-resource`: JSON citing the expected issuer, if it is given.
3. `git ls-remote <address>/` without identity: authentication failure (401), never any content.
4. Certificate valid for the requested name (`curl` without `-k`).

### 5.4 `dist/railway/README.md`

Section 4 rewritten: a single secret (`RAILWAY_API_TOKEN`), identifiers found by name,
chain `cd-dist → cd-e2e-live → cd-railway`. Sections 1 to 3 keep the manual
instructions for whoever hosts their own instance.

### 5.5 Validation of sub-package B

Commands 1 to 7 of §10. Then, after merge, the checklist §4.3 and §4.4 of the master plan.

## 6. Sub-package C — end-to-end test on the real GitHub

Independent of A. Specification: master plan §5.

### 6.1 `cli/Cargo.toml`

Add `rustls-tls-native-roots` to the options of `reqwest` (keeping `rustls-tls`), update
`Cargo.lock`. Proof: `gfct auth login` against the fake provider succeeds with
`SSL_CERT_FILE` pointing to a file that contains its authority, and fails without it.

### 6.2 `tests/e2e/oidc/mock-idp.py`

Additions, without changing the existing behavior (`run-oidc-e2e.sh` must pass as is):

1. Identity table: `alice`, `bob`, `etienne` → `sub` (`user_<name>`) and address
   (`<name>@externe.example`, the convention already used by `run-oidc-e2e.sh`).
2. `GET /authorize` on the HTTPS server. Required parameters: `response_type=code`,
   `client_id`, `redirect_uri` (must start with `http://127.0.0.1:`), `state`,
   `code_challenge`, `code_challenge_method=S256`; `nonce` and `login_hint` optional.
   Response: 302 to `redirect_uri?code=<random>&state=<state>`. The code, single-use and
   valid 60 s, remembers `client_id`, `redirect_uri`, `code_challenge`, `nonce`, identity
   (`login_hint`, otherwise variable `MOCK_IDP_USER`, otherwise `alice`). Missing parameter: 400.
3. `POST /oauth/token` with `grant_type=authorization_code`: checks `code`, `client_id`,
   `redirect_uri` and that `base64url(sha256(code_verifier))` equals the `code_challenge`; otherwise
   `invalid_grant`. Returns `id_token` (`iss`, `sub`, `aud` = `client_id`, `email`,
   `email_verified`, `nonce`, `iat`, `exp` = +3600), `access_token`, `refresh_token`
   (`rt-<identity>`), `token_type`, `expires_in`.
4. `grant_type=refresh_token`: also accept `rt-<identity>` and return a token for this
   identity; `valid-refresh-token` keeps exactly its current behavior.

### 6.3 `tests/e2e/live/`

- `seed.sh <folder>`: builds the starting tree of §5.3 and a single commit with
  `GIT_AUTHOR_NAME=GitFacet CD`, `GIT_AUTHOR_EMAIL=cd@gitfacet.test`, author and
  commit dates `2026-01-01T09:00:00Z`, message `seed: état initial cd-e2e-live`, without signature
  (`commit.gpgsign=false`), line endings not converted (`core.autocrlf=false`). Displays
  the identifier of the commit.
- `SEED_SHA`: this identifier, on one line. `seed.sh` fails if it obtains anything else.
- `fake-browser.sh <address>`: replaces the browser. Adds `&login_hint=$FAKE_BROWSER_USER`
  to the received address, then `curl -sS -L --cacert "$FAKE_BROWSER_CA" --max-redirs 5`. The last
  hop reaches the local listener of `gfct`.

### 6.4 `tests/e2e/run-cd-live-github.sh`

Interface: without an argument, full run; `--reset-only`, reset and release of the
lock. Inputs and scenarios L1a to L6: master plan §5.3. Imposed structure:

1. Guard: empty `CD_E2E_GITHUB_TOKEN` → code 2. Mask the token and `base64("x-access-token:<token>")`.
2. Functions `gh_git` (direct git to GitHub, token in the header through `GIT_CONFIG_COUNT`,
   `GIT_CONFIG_KEY_0`, `GIT_CONFIG_VALUE_0`, `GIT_TERMINAL_PROMPT=0`) and `gw_git <identity>`
   (git through the gateway, with the identity's `GF_CONFIG_DIR`).
3. `acquire_lock`, `release_lock` (reference `refs/locks/cd-e2e-live`, §5.2).
4. `reset_remote`: the four steps of the reset.
5. Setup: fake provider, trust files, container, `gfct` logins.
6. One function per scenario, called by `run_case <name> <function>` which counts successes and
   failures and continues after a failure (except a setup failure).
7. Exit `trap`: container logs in `tests/e2e/.work/cd-live/`, stop of the
   container and of the fake provider. The final reset stays in the `if: always()` step
   of the workflow, so that it takes place even if the script is killed.

Logs: each line goes through a filter that replaces the token and the identity tokens with
`***`.

Two points to observe at the first run, with no consequence on the design:

- The exact text of the refusal for each L2 case: the test requires `git-acl: refusé` and a non-zero
  exit code, not the rest of the message.
- The result of L4b (accepted or refused): the test only requires the two invariants.

### 6.5 `cd-e2e-live.yml`

Header and steps: master plan §5.2. Details:

- `timeout-minutes: 30`; `runs-on: ubuntu-latest` (the `--network host` mode requires it).
- Job condition:
  `github.event_name == 'workflow_dispatch' || github.event.workflow_run.conclusion == 'success'`.
- `gfct`: `cargo build --release --manifest-path cli/Cargo.toml`, binary added to the `PATH`.
- The `--reset-only` step is `if: always()` and receives the token.
- The republication of `dist-release` is `if: success()`, with `include-hidden-files: true` and
  `retention-days: 7`, as in `cd-dist.yml`.

### 6.6 Validation of sub-package C

Commands 3 to 6 and 8 of §10, plus a manual run of `cd-e2e-live` on the branch
(`gh workflow run cd-e2e-live.yml --ref <branch>`), twice in a row: both must
succeed, and `git ls-remote` of the test repository must return `SEED_SHA` after each one.

## 7. Sub-package D — SaaS

Depends on A. Deliverable testable alone up to `tofu validate` and the dry run; the
real deployment waits for the application packages (master plan §6.7).

### 7.1 `infra/envs/staging/`

`backend "pg" { schema_name = "staging" }`. Variables in addition to those of §5.1:

| Variable | Default |
|---|---|
| `gateway_image`, `web_image` | none |
| `ghcr_pull_username`, `ghcr_pull_token` | none |
| `clerk_secret_key`, `clerk_publishable_key` | none |
| `github_app` (secret object: `id`, `private_key`, `webhook_secret`, `client_id`, `client_secret`) | none |
| `web_domain`, `gateway_domain` | `staging.gitfacet.com`, `git-staging.gitfacet.com` |
| `secrets_version` | `"1"` |
| `e2e_tenants` | `tenant-a` and `tenant-b`: organization `e2e-tenant-a`/`e2e-tenant-b`, account `e2e-a@gitfacet.test`/`e2e-b@gitfacet.test` |

`main.tf`:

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

`outputs.tf`: `project_id`, `environment_id`, `deployed_images`, `service_ids`,
`gfct_client_id`, `e2e_org_ids`, `e2e_user_ids`, `dns_records`.

### 7.2 `infra/envs/prod/`

`backend "pg" { schema_name = "prod" }`. The prod root creates the dedicated Railway project
`gitfacet-saas-prod` with its default `production` environment. The address of the database comes
from `PG_CONN_STR`, as for the rest.
- `web_domain = "gitfacet.com"`, `gateway_domain = "git.gitfacet.com"`,
  `oidc_issuer = "https://clerk.gitfacet.com"`, `jwt_template_name = "git-acl"`, `e2e_tenants = {}`.
- Variable `clerk_dns_records` (same form as `records` of the `dns` module, empty default), merged
  with `module.railway.dns_records`.
- `github` module: `environment = "production"`, `reviewer_user_ids = var.reviewer_user_ids`,
  `manage_main_ruleset = false` (the rule is set by `oss-demo`).
- Resource `github_repository_environment.plan`: environment `production-plan`, without
  approval (master plan §7.1).

As long as decision D1 is not taken, `tofu validate` passes and `tofu plan` fails on the
validation of the `dns` module: this is the expected behavior, not to be worked around.

### 7.3 `infra/docker/web.Dockerfile`

Build context: the root of the repository. Two stages, base `node:22-bookworm-slim`:

1. Build: `npm ci` then `npm run build` in `web/`. Build arguments
   `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `NEXT_PUBLIC_CLERK_SIGN_IN_URL`,
   `NEXT_PUBLIC_CLERK_SIGN_UP_URL` (none is secret).
2. Runtime: `postgresql-client`, the build output, `web/db/migrations` copied
   to `/app/db/migrations`, `infra/scripts/migrate.sh` copied to `/app/migrate.sh`, unprivileged
   user, `CMD` = start of Next.js on `$PORT` and `$HOSTNAME`.

Label `org.opencontainers.image.source=https://github.com/eltonio450/git-acl`: it
attaches the package to the repository, which keeps it private and gives the workflow's token the right to
push it.

### 7.4 `infra/scripts/migrate.sh`

Inputs: `DATABASE_URL`, `MIGRATIONS_DIR` (default `/app/db/migrations`). With `psql` and
`ON_ERROR_STOP=1`:

1. `pg_advisory_lock` on a fixed constant, for the duration of the session.
2. `create table if not exists schema_migrations (version text primary key, applied_at timestamptz not null default now())`.
3. For each `*.sql` in name order, if it is not recorded: run it and record it
   in the **same** transaction.
4. Displays the applied files; non-zero code at the first error.

Two simultaneous runs must apply each file only once.

### 7.5 `cd-saas.yml`

Graph of the jobs and role of each one: master plan §7.2. Details:

- First job `gate`: output `enabled` = `vars.SAAS_CD_ENABLED == 'true'`; all the others
  depend on it.
- Image tags: `ghcr.io/eltonio450/gitfacet-gateway-saas:<sha>`,
  `ghcr.io/eltonio450/gitfacet-web:<sha>-staging`, `…:<sha>-production`.
- Path of the gateway's Dockerfile: repository variable `GATEWAY_SAAS_DOCKERFILE`; absent
  or file not found → failure of the `build` job with a message that refers to §6.7.
- "Private image" proof: request an anonymous token from
  `https://ghcr.io/token?scope=repository:eltonio450/<name>:pull`, then `GET` of the manifest by
  its digest; any 200 response makes the job fail.
- Each job that runs `tofu`: installation of OpenTofu at the version of
  `infra/versions.tofu.env`, `create-tfstate-db.sh` (`ensure` mode for the deployments),
  `source infra/scripts/tofu-env.sh`, `tofu -chdir=infra/envs/<root> init -input=false`.
- Previous digests: `tofu output -json deployed_images` **before** the apply,
  passed to the rollback jobs through the job outputs. At the very first
  deployment there are none: the rollback is then skipped, with an announcement.
- Apply: `tofu apply -auto-approve -lock-timeout=10m -var gateway_image=… -var web_image=…`.
- Production jobs: `environment: production`; preproduction: `environment: staging`.
- Manual launch: inputs `gateway_image`, `web_image_staging`, `web_image_production`
  (full references with digest) and `target` (`staging` or `production`); skips `build`.

### 7.6 `tests/e2e/run-saas-tenants.sh` and `clerk-mint-git-token.sh`

Specification: master plan §7.2. Inputs: `GATEWAY_URL`, `CLERK_SECRET_KEY` (test
instance), `CD_E2E_GITHUB_TOKEN`, and the JSON output `e2e_org_ids`/`e2e_user_ids` of the
`staging` root. The script reuses `tests/e2e/live/seed.sh` (with one marker per tenant) and the
lock and reset functions, to be extracted into `tests/e2e/live/lib.sh`.

`clerk-mint-git-token.sh <user_id> <template>`: `POST /v1/sessions` (`user_id`), then
`POST /v1/sessions/{id}/tokens/{template}`; displays the token on standard output, nothing else.
Refuses to run if the key does not start with `sk_test_`.

Point to confirm at the first run: that a session created by the API does carry an
active organization, hence that the token contains `org_id`. Otherwise, the tenant is deduced from
the repository address and from the membership checked by the site's internal interface; it is up to the
gateway package to decide, the test does not change.

### 7.7 Validation of sub-package D

Commands 1 to 7 of §10. The first real deployment requires, in order: `GHCR_PULL_TOKEN`,
preproduction GitHub App created (sub-package E), application packages delivered, then
`SAAS_CD_ENABLED=true`.

## 8. Sub-package E — checks, GitHub App, safeguards

### 8.1 `infra-ci.yml`

Specification: master plan §7.1. Details:

- `plan`: `needs: [static]`, matrix `root: [oss-demo, staging, prod]`, `fail-fast: false`,
  `environment` = `production-plan` for `prod`, none for the others.
- Images to plan: `tofu output -json deployed_images`; if empty,
  `ghcr.io/eltonio450/gitfacet-<name>:bootstrap`.
- Pull request comment: one per root, updated from one run to the next
  (hidden marker in the text), containing only the summary (`tofu show -no-color plan.bin`,
  truncated to 60,000 characters). The secret values are already masked there by OpenTofu.
- On `main`: the same jobs, without comment. No apply: the apply of
  `oss-demo` is done by manual launch of `infra-ci` with the input `apply: oss-demo`, that
  of `staging` and `prod` by `cd-saas`.

### 8.2 `infra/github-app/create-app.sh <staging|production>`

Specification: master plan §8. Details:

- Requires `gh` logged in with the right to write the repository's environment secrets, `jq`,
  `python3`.
- Preproduction variant computed by `jq` from `manifest.json`: name `GitFacet Staging`,
  replacement of `https://gitfacet.com` by `https://staging.gitfacet.com` in `url`,
  `hook_attributes.url`, `callback_urls[]`, `setup_url`; `public: false`.
- Local server on `127.0.0.1:8765`, stopped after a single callback or 10 minutes.
- Random `state`, compared with the callback; difference → abort without exchange.
- The response of the exchange is never written on disk nor displayed; each value goes into
  `gh secret set <NAME> --env <environment> --repo eltonio450/git-acl` through standard input.
- End: displays the numeric identifier, the short name of the App and the address
  `https://github.com/apps/<short name>/installations/new`.
- `--dry-run` option: displays the manifest that would be sent, and stops.

### 8.3 `tests/ci/verify-dist-and-workflows.sh`

Add the six rules of §9 of the master plan, in the existing section 2 (same Python
or `yq` style as the rules in place), and extend section 1:

- `shellcheck` and `bash -n` on `infra/**/*.sh`, `tests/e2e/run-cd-live-github.sh`,
  `tests/e2e/smoke-deployed.sh`, `tests/e2e/run-saas-tenants.sh`, `tests/e2e/live/*.sh`.
- The list of mandatory workflows gains `cd-e2e-live.yml`, `infra-ci.yml`, `cd-saas.yml`.

Rule 5 (settings of `oss-demo` equal to `dist/railway/railway.toml`) compares the four
values read by regular expression in the two files; no HCL parser to install.

### 8.4 `ci.yml`

No existing job changes. The `dist-docker-build` job already runs
`verify-dist-and-workflows.sh`: the new rules therefore run there without addition. Only addition:
a step `python3 -m py_compile tests/e2e/oidc/mock-idp.py infra/tests/mock-apis.py` in that
same job.

## 9. Dry run (`infra/tests/dry-run.sh`)

Goal: really run the scripts and the `dns` module against fake local services,
without any secret or access to the real accounts. Dependencies: `python3`, `jq`, `curl`, `tofu`,
and Docker for step 7 (skipped with an announcement if `DRY_RUN_SKIP_DOCKER=1`).

`infra/tests/mock-apis.py serve <folder> <ready file>` (standard library only)
starts three HTTP servers on free ports of `127.0.0.1`, writes their addresses into the
ready file and keeps a log of each call received (`calls.jsonl`):

| Fake service | Behavior |
|---|---|
| Railway | `POST /graphql/v2`. Memory: projects, environments, services, variables, volumes, network access. Answers the queries and mutations used by `create-tfstate-db.sh`, `railway-ids.sh` and `railway-domain-status.sh`. Any other operation: `errors`. `Authorization` header required. |
| GoDaddy v3 | `GET`/`POST /zones/{zone}/dns-records`, `PUT`/`DELETE …/{recordId}`. Applies the real rules: `type` and `name` filters, pagination, `ttl` outside 600–86,400 → 422, CNAME on `@` → 422, name+type duplicate for a CNAME → 409, unknown `recordId` → 404. No read by identifier (404), like the real API. |
| Clerk | `GET`/`PATCH /v1/oauth_applications/{id}`. A `MOCK_CLERK_IGNORE_PKCE=1` mode ignores `pkce_required`, to check that the script detects it. |

`infra/tests/dns-fixture/main.tf`: a minimal root with local state, which wires `restapi`
to the fake GoDaddy (`uri` received as a variable) and calls `modules/dns` with the records
received as a variable.

Steps of `dry-run.sh`, each displayed `OK` or `FAILED`:

1. `create-tfstate-db.sh --print-only` on an empty fake Railway: code 3.
2. `create-tfstate-db.sh --print` (with `TFSTATE_SKIP_WAIT=1`): creates project, service, volume,
   network access; the returned address has the expected form.
3. Second run: no mutation in the log, identical address.
4. `railway-ids.sh gitfacet-tfstate production postgres`: three identifiers; unknown name: code 4.
5. `clerk-oauth-app-ensure.sh`: one `PATCH` the first time, none the second; with
   `MOCK_CLERK_IGNORE_PKCE=1`: code 1.
6. `dns` module: `tofu apply` creates two records (one CNAME, one TXT);
   `tofu plan -detailed-exitcode` returns 0; changing a value produces a `PUT`;
   `tofu destroy` produces two `DELETE`s; a CNAME on `@` and a `ttl` of 300 make the
   plan fail **before** any call (empty log). `godaddy-dns-audit.sh` flags a pre-existing
   `A` record on `@` (code 2).
7. `migrate.sh` against a disposable `postgres:17`: two simultaneous runs, each file
   applied once; a faulty migration leaves the `schema_migrations` table without its line.

Out of reach of the dry run: the Railway and Clerk providers themselves, whose
service address cannot be configured. They are covered by `tofu validate` then by the
real plan on pull request.

## 10. Validation commands

To be run from the root of the repository. All must exit with code 0.

```bash
# 1. Formatting
tofu fmt -check -recursive infra

# 2. Validity of each root and of the test root (without remote state, without secret)
for r in infra/envs/oss-demo infra/envs/staging infra/envs/prod infra/tests/dns-fixture; do
  tofu -chdir="$r" init -backend=false -input=false >/dev/null && tofu -chdir="$r" validate
done

# 3. Shell scripts
shellcheck infra/bootstrap/*.sh infra/scripts/*.sh infra/github-app/*.sh infra/tests/*.sh \
  tests/e2e/run-cd-live-github.sh tests/e2e/smoke-deployed.sh tests/e2e/run-saas-tenants.sh \
  tests/e2e/live/*.sh

# 4. Workflows
actionlint .github/workflows/*.yml

# 5. Repository safeguards (old and new rules)
bash tests/ci/verify-dist-and-workflows.sh

# 6. Non-regression of the existing suite, after modification of the fake provider and of gfct
python3 -m py_compile tests/e2e/oidc/mock-idp.py infra/tests/mock-apis.py
cargo fmt --manifest-path cli/Cargo.toml -- --check
cargo test --manifest-path cli/Cargo.toml
bash tests/e2e/run-oidc-e2e.sh

# 7. Dry run and configuration analysis
bash infra/tests/dry-run.sh
trivy config --exit-code 1 --severity HIGH,CRITICAL infra
jq -e '.default_events == [] and .public == true
       and .default_permissions == {"contents":"write","metadata":"read"}' \
  infra/github-app/manifest.json
bash infra/github-app/create-app.sh staging --dry-run | jq -e '.name == "GitFacet Staging" and .public == false'

# 8. Live test, on a workstation, with the test repository's token in the environment
./dist/assemble.sh /tmp/git-acl-dist-live
docker build -t git-acl-release:live /tmp/git-acl-dist-live
bash tests/e2e/run-cd-live-github.sh
bash tests/e2e/run-cd-live-github.sh --reset-only
```

Command 8 is the only one that touches a real service (the `gitfacet/git-acl-cd-e2e` repository).

## 11. Definition of "done"

| Sub-package | Done when |
|---|---|
| A | Commands 1 to 4 and 7 green; `infra/README.md` describes the bootstrap, the mapping of the secrets and the takeover of an existing DNS record |
| B | Commands 1 to 7 green; after merge, two successful automatic deployments of the demo on `https://demo.gitfacet.com`, verification included |
| C | Commands 3 to 6 and 8 green; two successive manual runs of `cd-e2e-live` green; `git ls-remote` of the test repository returns `SEED_SHA` after each one; a deliberate failure of a scenario prevents `cd-railway` from starting |
| D | Commands 1 to 7 green; `cd-saas` with `SAAS_CD_ENABLED` absent ends in success without building anything |
| E | Commands 4, 5 and 7 green; a plan appears as a comment on a pull request that touches `infra/`; a request coming from an external fork does not run `plan` |

Proof expected in each pull request: the output of the relevant commands, and the link
to the workflow run.

## 12. What is not in this package

1. Decisions D1 to D5 and the creation of the tokens: they fall to Antoine (master plan §1).
2. The multi-repository gateway, the replacement of the site's database driver, the
   GitHub App routes: application packages (master plan §6.7).
3. The Cloudflare variant of the `dns` module, if D1 retains it: same interface (`zone`,
   `records`), provider `cloudflare/cloudflare`, to be specified at that time.
4. The removal of the old `gitfacet-demo` project: done by hand by Antoine, after the
   checklist of §4.4 of the master plan.
