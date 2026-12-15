# Master plan — declarative infrastructure, DNS, Railway and GitFacet delivery pipelines

Wave 1: design and specification only. Nothing in this document is applied yet.
The execution specification of wave 2 is in
[`opus-infra-package.md`](opus-infra-package.md); the manifest of the GitHub App is in
[`infra/github-app/manifest.json`](../../infra/github-app/manifest.json).

Vocabulary used everywhere:

- **OpenTofu** (`tofu`): tool that reads files describing the desired infrastructure and creates
  or corrects it. A **provider** is the plugin that talks to a given service
  (Railway, Clerk…). The **state** is the file where OpenTofu records what it has created.
- **Root**: an `infra/envs/<name>/` folder that is applied in one block, with its own state.
- **Digest**: the `sha256:…` identifier of a Docker image, which never changes
  for a given content, unlike a tag such as `latest`.
- **Gateway**: the `git-acl-gateway` server; **web**: the Next.js application of `web/`.

## 1. Summary

Six subjects, in the order in which wave 2 delivers them.

1. **OpenTofu state** in a Railway Postgres database (`gitfacet-tfstate`), created by an
   idempotent script; no new secret: the address of the database is deduced from `RAILWAY_API_TOKEN`.
2. **Migration of the open source demo** from `gitfacet-demo` to `gitfacet-oss-demo`, described by
   `infra/envs/oss-demo/`.
3. **End-to-end test on the real GitHub** (`cd-e2e-live`), run between the assembly of
   the image and its deployment; the deployment only takes place if it succeeds.
4. **SaaS** staging project `gitfacet-saas` and dedicated production project
   `gitfacet-saas-prod`, described by `infra/envs/staging/` and `infra/envs/prod/` and four modules.
5. **Pipelines** `infra-ci.yml` (checks on each pull request) and `cd-saas.yml`
   (build, preproduction, tests, promotion to production with human approval).
6. **Public GitHub App** `GitFacet`, created from a manifest.

### Structuring choices

| # | Choice | Reason |
|---|---|---|
| C1 | Two Railway providers in the same module: `lachieh/railway` for projects, environments, services, database and volume; `terraform-community-providers/railway` for the custom domains only. | The first one places each resource in **one** environment (essential to have a different image digest in preproduction and in production) but does not return the DNS records of a domain. The second returns them, but applies the settings of a service to **all** environments (`environmentId: null` in its code). |
| C2 | GoDaddy DNS managed by `Mastercard/restapi` wired to the v3 API. | No GoDaddy provider speaks the v3 API with a `Bearer` token; `CruGlobal/godaddy` uses the v1 API and the key/secret pair. |
| C3 | The OAuth client of the CLI is created by `clerk_oauth_application`, then completed by a script (`pkce_required`). | The Clerk provider sends neither `redirect_uris` nor `pkce_required`. |
| C4 | The Railway identifiers are no longer GitHub secrets: they are found by name at each run with `RAILWAY_API_TOKEN`. | Removes `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` and any drift between secrets and reality. |
| C5 | Deploying the SaaS = `tofu apply` with the image digests as variables. | The provider waits for the end of the deployment and fails if it fails; rolling back = reapplying the previous digests. |
| C6 | The private images are pushed by `docker push`, not by `docker/build-push-action` with `push: true`. | `tests/ci/verify-dist-and-workflows.sh` requires `push: false` on this action in all workflows. |
| C7 | `default_events` of the manifest is empty. | `installation` and `installation_repositories` are not subscriptions: GitHub sends them automatically and **refuses** a manifest that lists them. |

### Decisions that fall to Antoine

| # | Decision | Blocks | Recommendation |
|---|---|---|---|
| D1 | `gitfacet.com` without a subdomain cannot point to Railway with GoDaddy DNS (see §2.3). | Web production only. | Entrust the DNS zone to Cloudflare (free), or take `www.gitfacet.com` as the address of the site. |
| D2 | The `eltonio450/git-acl` repository is private on a personal account: the human approval of an environment and the branch rules require GitHub Pro. | Production barrier. | Check the account's plan; failing that, promotion by manual launch (§7.2). |
| D3 | Create two tokens: `GHCR_PULL_TOKEN` and `INFRA_GITHUB_TOKEN` (§3.4). | SaaS (not the demo). | — |
| D4 | Create the production Clerk instance and provide its keys and its DNS records (§6.5). | Production only. | — |
| D5 | Repository served by the demo and associated token (§4.2). | Migration of the demo. | Reuse the values of the old service. |

## 2. What the providers can really do

Everything below was read in the real schemas (`terraform providers schema -json` after
downloading the providers), in the source code of the providers, in the official
description of the GoDaddy v3 API and by querying the public schema of the Railway API. A
skeleton of the four modules and of the `staging` root was validated with OpenTofu 1.13.11
(`tofu validate`: valid configuration).

Selected versions, all present in the OpenTofu registry:

| Provider | Version | Remark |
|---|---|---|
| `lachieh/railway` | `0.1.0` (exact) | Published on October 31, 2026, a single version: to pin strictly. |
| `terraform-community-providers/railway` | `~> 0.6.3` | Local name `railwayc`. |
| `buildwithdeck/clerk` | `~> 0.7.3` | |
| `Mastercard/restapi` | `~> 3.0.0` | Alias `godaddy`. |
| `integrations/github` | `~> 6.13` | |
| `hashicorp/random` | `~> 3.9` | |

OpenTofu: `>= 1.11` mandatory (secret variables never written into the state); the pipeline
uses `1.13.11`. `terraform` 1.9.8, installed locally, is not enough.

### 2.1 Clerk (`buildwithdeck/clerk`)

With the instance key only (`CLERK_API_KEY`, which is given the value of
`CLERK_SECRET_KEY`), without a platform key:

| Need | Resource | Covered |
|---|---|---|
| Organizations enabled | `clerk_application_settings` (`enable_organizations`, unique per instance) | Yes |
| OAuth client of the CLI | `clerk_oauth_application`: `name`, `callback_url` (a single address), `scopes` (text, space-separated), `public`, `consent_screen_enabled`; returns `client_id`, `discovery_url` | Partial |
| Git token template | `clerk_jwt_template`: `name`, `claims` (JSON), `lifetime` | Yes |
| Test organizations, accounts and memberships | `clerk_organization`, `clerk_user`, `clerk_organization_membership` | Yes |
| Allowed redirect addresses | `clerk_redirect_url` | Yes |
| Application creation, production domain, instance configuration | `clerk_application`, `clerk_domain`, `clerk_instance_config` | **No**: require the platform key (`CLERK_PLATFORM_API_KEY`, beta) |

Limit of the OAuth client: the provider sends `callback_url` (field marked obsolete by
Clerk), `scopes`, `public`, `consent_screen_enabled`, and nothing else. The Clerk API, for its part,
accepts `redirect_uris` (list), `pkce_required` and `public` at creation as well as at
modification (`PATCH /v1/oauth_applications/{id}`). Clerk documents the CLI client with
`redirect_uris: ["http://127.0.0.1/callback"]` (without port: the real port only appears in
the authorization request), `public: true`, `pkce_required: true`.

Selected extension: `clerk_oauth_application` creates the client with
`callback_url = "http://127.0.0.1/callback"` and `public = true`, then
`infra/scripts/clerk-oauth-app-ensure.sh` sends
`{"pkce_required": true, "redirect_uris": ["http://127.0.0.1/callback"]}`, reads the object back and
fails if one of the two fields differs. `public` can no longer change after creation.

### 2.2 Railway

`RAILWAY_API_TOKEN` is a workspace token, sent as `Authorization: Bearer`; both
providers accept it as is.

`lachieh/railway` (resources placed per environment):

| Need | Resource and attributes |
|---|---|
| Project | `railway_project`: `name`, `workspace_id`, `default_environment_name`; returns `default_environment_id` |
| Environment | `railway_environment`: `project_id`, `name` |
| Service from a private image | `railway_service`: `source.image.image` (tag or digest), `deploy.registry_credentials { username, password }` |
| Service fed by `railway up` | `railway_service`: `source.empty {}` |
| Health, restart, pre-deployment command | `deploy.healthcheck_path`, `healthcheck_timeout`, `restart_policy_type`, `restart_policy_max_retries`, `pre_deploy_command` (list) |
| Variables | `variables` (visible), `secret_variables` + `secret_variables_version` (sent, never written into the plan or the state), `preserve_variables` (set by hand, kept), `variable_references` (value of another resource, e.g. `DATABASE_URL`) |
| Managed Postgres | `railway_database`: `engine = "postgres"`; creates its volume `<name>-volume` |
| Volume | `railway_volume`: `name`, `size_mb`; mounted by `volume_mounts = { "/cache/josh" = <name> }` |
| Wait for the deployment | `wait_for_deployment { timeout }`: the apply fails if the deployment fails |
| Railway identifier of the service | attribute `railway_id` |

Three behaviors to know:

- The configuration of a service is its entire definition: an unwritten setting reverts to
  Railway's default value, an unlisted variable is deleted. Unlisted domains,
  on the other hand, stay attached.
- Railway does not prevent two simultaneous applies on the same environment: only one at
  a time (state lock + concurrency group of the workflows).
- The call quota is per workspace (1,000 per hour on the Hobby plan, 10,000 on Pro);
  a plan costs about 5 calls per environment and 2 per resource.

Custom domains: `lachieh/railway` only accepts `custom_domains = { "<host>" = { port } }`
and returns no DNS record. `terraform-community-providers/railway` returns, for
`railway_custom_domain`: `host_label`, `zone`, `dns_record_value` (target of the CNAME),
`verification_host_label` and `verification_record_value` (TXT record proving
ownership). It reads `status.dnsRecords[0]`, `verificationDnsHost` and `verificationToken` from the Railway
API; it does not return the requested record type (`recordType`).

Railway requires both records: without the TXT, the domain answers 404 even if the CNAME
is in place.

### 2.3 GoDaddy, v3 API

Base: `https://api.godaddy.com/v3/domains`, header `Authorization: Bearer <token>`.

| Operation | Call | Response |
|---|---|---|
| List | `GET /zones/{zone}/dns-records?type=&name=&page=&pageSize=` (100 at most per page) | `{ "items": [...], "links": [...] }` |
| Create | `POST /zones/{zone}/dns-records` | `201`, the record with its `recordId` |
| Replace | `PUT /zones/{zone}/dns-records/{recordId}` (all fields) | `200` |
| Delete | `DELETE /zones/{zone}/dns-records/{recordId}` | `204` |

A record: `name` (relative to the zone, `@` for the root), `type`, `data` (the value),
`ttl` (caching duration, from 600 to 86,400 seconds), all mandatory; `recordId` is
assigned by GoDaddy. Allowed types: `A`, `AAAA`, `CNAME`, `MX`, `TXT`, `NS`, `SRV`, `SOA`, `CAA`.
Writes are immediate.

Four consequences:

- **No read of a record by its identifier.** `restapi_object` therefore reads the
  filtered list and looks for the `recordId` in it (`read_search`).
- **No CNAME at the root** (stated explicitly by the description of the type), and no
  `ALIAS` type. Railway requests a CNAME; its documentation lists GoDaddy among the DNS hosts
  incompatible with a root domain and recommends entrusting the zone to Cloudflare. This is
  decision D1. The subdomains (`git`, `staging`, `git-staging`, `demo`) are not concerned.
- **Minimum caching duration of 600 s**: a DNS fix takes up to 10 minutes to be seen.
- **An already present record** (GoDaddy parking page on `@` or `www`) makes the
  creation fail: `infra/scripts/godaddy-dns-audit.sh` lists them before the first apply.

### 2.4 GitHub (`integrations/github`)

| Need | Resource |
|---|---|
| Actions environment and human approval | `github_repository_environment`: `environment`, `reviewers { users }` (numeric identifiers, 6 at most), `prevent_self_review`, `can_admins_bypass`, `deployment_branch_policy` |
| Branches allowed to deploy | `github_repository_environment_deployment_policy`: `branch_pattern` |
| Environment variables and secrets | `github_actions_environment_variable`, `github_actions_environment_secret` (`value`) |
| Rules on `main` | `github_repository_ruleset` (`deletion`, `non_fast_forward`, `pull_request`, `required_status_checks`) |

The automatic token of a workflow can manage neither environments nor rules: a dedicated
token is needed (`INFRA_GITHUB_TOKEN`, §3.4).

## 3. Architecture of `infra/`

### 3.1 Tree

```text
infra/
  README.md
  versions.tofu.env                 # OpenTofu and Trivy versions read by the workflows
  bootstrap/
    create-tfstate-db.sh            # state database: creates it if absent, returns PG_CONN_STR
  modules/
    clerk/    {main,variables,outputs,versions}.tf
    railway/  {main,variables,outputs,versions}.tf
    dns/      {main,variables,outputs,versions}.tf
    github/   {main,variables,outputs,versions}.tf
  envs/
    oss-demo/ {backend,providers,main,variables,outputs}.tf + .terraform.lock.hcl
    staging/  (same)
    prod/     (same)
  scripts/
    railway-gql.sh                  # one call to the Railway API, errors handled
    railway-ids.sh                  # project/environment/service → identifiers, by name
    railway-domain-status.sh        # verification and certificate state of a domain
    clerk-oauth-app-ensure.sh       # completes the OAuth client (PKCE, redirect address)
    clerk-mint-git-token.sh         # Git token of a test account (SaaS tests)
    godaddy-dns-audit.sh            # lists the zone and flags conflicts (read only)
    migrate.sh                      # SQL migrations, embedded in the web image
    tofu-env.sh                     # prepares the environment of a `tofu` (PG_CONN_STR, TF_VAR_*)
  docker/
    web.Dockerfile                  # private image of the site
  github-app/
    manifest.json
    create-app.sh                   # creation of the App in one action
  tests/
    mock-apis.py                    # fake Railway, GoDaddy and Clerk for the dry run
    dns-fixture/main.tf             # minimal root that applies the dns module on the fake GoDaddy
    dry-run.sh
```

### 3.2 Remote state

Postgres database of the Railway project `gitfacet-tfstate`, in the `Git Facet` workspace
(`0bd3c23c-5f19-401e-9671-801c378e8e30`). A single database, `tfstate`, three schemas:

| Root | Schema | Contains |
|---|---|---|
| `infra/envs/oss-demo` | `oss_demo` | Project `gitfacet-oss-demo`, OAuth client of the demo, `demo` DNS, repository rules |
| `infra/envs/staging` | `staging` | Project `gitfacet-saas`, `staging` environment, test Clerk, preproduction DNS |
| `infra/envs/prod` | `prod` | Project `gitfacet-saas-prod`, `production` environment, production DNS |

Each root declares only the schema; the address comes from the environment variable
`PG_CONN_STR`, never from a file:

```hcl
terraform {
  required_version = ">= 1.11"
  backend "pg" {
    schema_name = "staging"
  }
}
```

The lock is a Postgres advisory lock: it drops by itself if the connection is cut, so there is
no forced unlock to plan for. OpenTofu creates schema, table and index at the first
`tofu init`.

The state is not encrypted by OpenTofu, on purpose: the secrets it contains (image pull
token, shared secret) are also readable in the Railway variables by anyone who has
access to the workspace, and it is this same access that gives the address of the database.
Encryption would add a secret to manage without reducing exposure. To enable if the state database
one day leaves this workspace.

### 3.3 `infra/bootstrap/create-tfstate-db.sh`

Inputs (environment variables): `RAILWAY_API_TOKEN` (mandatory), `RAILWAY_WORKSPACE_ID`
(default: the identifier above), `TFSTATE_PROJECT_NAME` (default `gitfacet-tfstate`),
`RAILWAY_GRAPHQL_ENDPOINT` (default `https://backboard.railway.com/graphql/v2`, redefined by
the dry run).

Two modes: `ensure` (default; creates what is missing) and `--print-only` (creates nothing, fails if
the database does not exist; used by the plans on pull requests).

Steps, each one "look up, otherwise create":

1. `projects(workspaceId:)`: look up the project by name; otherwise
   `projectCreate(input: { name, workspaceId, defaultEnvironmentName: "production", isPublic: false })`.
2. `postgres` service: otherwise `serviceCreate` with the image
   `ghcr.io/railwayapp-templates/postgres-ssl:17` and the variables `POSTGRES_USER=tfstate`,
   `POSTGRES_DB=tfstate`, `POSTGRES_PASSWORD=<openssl rand -hex 24>`,
   `PGDATA=/var/lib/postgresql/data/pgdata`.
3. Volume: otherwise `volumeCreate(input: { projectId, environmentId, serviceId, mountPath: "/var/lib/postgresql/data" })`.
4. Network access: `tcpProxies(environmentId, serviceId)`; otherwise
   `tcpProxyCreate(input: { environmentId, serviceId, applicationPort: 5432 })`.
5. First deployment: `serviceInstanceDeployV2(environmentId, serviceId)` if the service has
   never been deployed, then wait (5 minutes at most) for an answer to `select 1`.
6. Read of the password through `variables(projectId, environmentId, serviceId)`: it is
   generated only at creation and never stored elsewhere.

Output: `PG_CONN_STR=postgres://tfstate:<password>@<domain>:<port>/tfstate?sslmode=require`.
Under GitHub Actions, the script first masks the password (`::add-mask::`), writes the line
into `$GITHUB_ENV` and displays nothing; elsewhere it only displays the line with `--print`.

Backups: the scheduling of the volume backups cannot be set through the providers'
API; it is enabled once by hand in Railway (checklist §4.4).

### 3.4 Secrets and variables

Already in place on `eltonio450/git-acl`: `CD_E2E_GITHUB_TOKEN`, `RAILWAY_API_TOKEN`,
`GODADDY_API_TOKEN`, `CLERK_SECRET_KEY`, `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`.

To be created by Antoine:

| Name | Nature | Minimal scope | Used for |
|---|---|---|---|
| `GHCR_PULL_TOKEN` (secret) and `GHCR_PULL_USERNAME` (variable) | **Classic** personal token `read:packages` (GitHub's image registry does not accept fine-grained tokens) | Read packages | Railway pulls the private images |
| `INFRA_GITHUB_TOKEN` (secret) | Fine-grained token on `eltonio450/git-acl` | Administration, Environments, Secrets, Variables: write | `github` provider |
| `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY`, `GITHUB_APP_WEBHOOK_SECRET`, `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | Environment secrets (`staging`, `production`) | — | Written by `create-app.sh` (§8) |
| Production `CLERK_SECRET_KEY`, `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` | Secrets of the `production` environment | — | Replace those of the repository in production |

To delete after the migration: `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID`.

Mapping to OpenTofu, done by `infra/scripts/tofu-env.sh`:

| Input | Becomes |
|---|---|
| `RAILWAY_API_TOKEN` | `TF_VAR_railway_token` (both Railway providers) and, through the bootstrap script, `PG_CONN_STR` |
| `CLERK_SECRET_KEY` | `CLERK_API_KEY` (provider) and `TF_VAR_clerk_secret_key` (site variable) |
| `GODADDY_API_TOKEN` | `TF_VAR_godaddy_api_token` |
| `INFRA_GITHUB_TOKEN` | `GITHUB_TOKEN` (`github` provider) |
| `GHCR_PULL_TOKEN`, `GHCR_PULL_USERNAME` | `TF_VAR_ghcr_pull_token`, `TF_VAR_ghcr_pull_username` |

The Railway token is never exported under the name `RAILWAY_TOKEN` in a step that runs the
Railway CLI: the CLI reads this name as a project token.

## 4. Open source demo: `gitfacet-demo` → `gitfacet-oss-demo`

### 4.1 What `infra/envs/oss-demo/` creates

| Resource | Detail |
|---|---|
| `railway_project.this` | `gitfacet-oss-demo`, `workspace_id` of the `Git Facet` workspace, default environment `production`, `prevent_destroy` |
| `railway_service.gateway` | `source = { empty = {} }`: the code arrives through `railway up` from `dist/release/` |
| Service settings | Same values as `dist/railway/railway.toml`: builder `DOCKERFILE`, `Dockerfile`, health `/ready` in 60 s, `ON_FAILURE`, 10 attempts. Without this copy, each apply would reset the default values that the `railway.toml` file would correct at the next deployment. |
| `module.clerk` | Public OAuth client `gfct-oss-demo` (§5.1), without token template |
| `railway_custom_domain.gateway` | `demo.gitfacet.com`, port 8080 |
| `module.dns` | `demo` CNAME and proof TXT, taken from the domain above |
| `module.github` | Rule on `main`: deletion and history rewriting forbidden (§5.4) |

Variables of the `gateway` service:

| Variable | Value |
|---|---|
| `IDENTITY_PROVIDER` | `oidc` |
| `OIDC_ISSUER` | `https://glorious-leech-9328.clerk.accounts.dev` |
| `OIDC_CLI_CLIENT_ID` | `module.clerk.gfct_client_id` |
| `PUBLIC_URL` | `https://demo.gitfacet.com` |
| `PORT` | `8080` |
| `GITHUB_REPO` | variable `demo_github_repo` (decision D5) |
| `GITHUB_TOKEN` | **not managed**: listed in `preserve_variables`, set once by hand in Railway |

`ORG_DOMAIN` and `OIDC_AUDIENCES` stay absent: this is the "Clerk profile" already covered by
`tests/ci/verify-dist-and-workflows.sh`.

No volume: the demo's cache stays ephemeral, as today.

### 4.2 Pipeline after migration

```text
ci (main) → cd-dist → cd-e2e-live → cd-railway (deploys, then verifies)
```

GitHub does not allow more than three workflows chained by `workflow_run`: the pipeline
counts exactly three after `ci`. The post-deployment verification is therefore a step of
`cd-railway`, not a fourth workflow.

Modified `cd-railway.yml`:

- Trigger: `workflow_run` on `cd-e2e-live` (instead of `cd-dist`), plus manual launch.
- First checks out the repository, then downloads the `dist-release` artifact that `cd-e2e-live`
  republished under the same name (`run-id: ${{ github.event.workflow_run.id }}` therefore stays unchanged).
- `infra/scripts/railway-ids.sh gitfacet-oss-demo production gateway` returns the three identifiers.
- Deploys with the workspace token:
  `RAILWAY_API_TOKEN=… railway up --ci --path-as-root --project <id> --environment <id> --service <id> --message <msg> dist/release`.
- Without `RAILWAY_API_TOKEN`: announcement and success without deploying, as today.
- Final step `tests/e2e/smoke-deployed.sh https://demo.gitfacet.com`: `/healthz` and `/ready`
  at 200, discovery `/.well-known/oauth-protected-resource` announcing the expected Clerk issuer and
  OAuth client, `git ls-remote` without identity refused with 401.

### 4.3 Sequence

1. `create-tfstate-db.sh`, then `tofu apply` of `oss-demo`: the project, the empty service, the
   OAuth client, the domain and the DNS exist. The old demo is not touched.
2. Antoine sets `GITHUB_TOKEN` on the new service and confirms `demo_github_repo` (D5).
3. Merge of the pull request that adds `cd-e2e-live.yml` and modifies `cd-railway.yml`. The first
   run on `main` deploys the new demo and runs the verification.
4. Acceptance by Antoine: `gfct auth login --url https://demo.gitfacet.com`, filtered clone, allowed
   push, refused push.
5. Rollback as long as step 6 is not done: revert the pull request; the
   old secrets and the old project are intact.

### 4.4 Checklist for removing `gitfacet-demo`

To be done by Antoine, once the acceptance is passed and two automatic deployments have succeeded:

1. Note the variables of the old service and check that none is missing from the new one.
2. Check that no client still points to the old `*.up.railway.app` address.
3. Delete the GitHub secrets `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID`.
4. Delete in Clerk the old OAuth client of the demo, if it exists.
5. Revoke the Railway project token of the old project.
6. Delete the `gitfacet-demo` project from the personal workspace.
7. Enable the backups of the `gitfacet-tfstate` volume.
8. Check that `dist/railway/README.md` (section 4) describes the new pipeline.

## 5. End-to-end test on the real GitHub

### 5.1 What the test proves

The image built from the distributable folder, launched as in production, connected over
HTTPS to `https://github.com/gitfacet/git-acl-cd-e2e.git`, does filter the reads and
writes into GitHub only what is permitted. The existing suites use a local Git upstream:
this one is the only one that goes through GitHub.

Identity: a fake local identity provider over TLS, and the real `gfct` binary.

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

A single `live` job, 30 minutes at most, run if the launch is manual or if `cd-dist`
succeeded:

1. Check out the repository at the tested commit (`github.event.workflow_run.head_sha`).
2. Download `dist-release` from the `cd-dist` run (manual launch: `./dist/assemble.sh`).
3. Install Rust (`dtolnay/rust-toolchain`, version of `ci.yml`) and the cache (`cli`).
4. Build the image with `docker/build-push-action` (`push: false`, `load: true`, tag
   `git-acl-release:live`, cache `scope=git-acl-dist`).
5. Run `bash tests/e2e/run-cd-live-github.sh` with `CD_E2E_GITHUB_TOKEN`.
6. `if: always()`: `bash tests/e2e/run-cd-live-github.sh --reset-only`.
7. `if: always()`: publish the logs (`tests/e2e/.work/cd-live/*.log`) as an artifact.
8. On success: republish the distributable folder under the name `dist-release`.

Without `CD_E2E_GITHUB_TOKEN`, the job **fails**: a skipped test would let the
deployment through.

Serialization, two levels:

- The concurrency group, with a fixed name, forbids two simultaneous runs, whatever
  the trigger. GitHub limit to know: only one run can wait in a
  group; a more recent one replaces the one that was waiting. No run is interrupted
  midway, but it is not a full queue. The last commit is always tested.
- A lock in the test repository itself, to cover a manual launch from a
  workstation: the reference `refs/locks/cd-e2e-live`, created by a push that fails if it exists.
  It carries the run identifier and the time; a lock older than 45 minutes is
  taken over by `--force-with-lease`. It is deleted at the end and by `--reset-only`.

### 5.3 `tests/e2e/run-cd-live-github.sh`

Inputs: `CD_E2E_GITHUB_TOKEN` (mandatory), `GITACL_IMAGE` (default `git-acl-release:live`),
`CD_E2E_REPO` (default `gitfacet/git-acl-cd-e2e`), `KEEP=1` to keep the container.

The token appears neither in an address nor in a command line: it goes to `git` through
`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_0=http.https://github.com/.extraheader`, and to the container through
`docker run -e GITHUB_TOKEN` (value read from the environment). The script masks the token and its
base64-encoded form in the logs.

**Deterministic reset** (at the start, and alone with `--reset-only`):

1. Build the starting tree locally, with fixed author, dates and message: the resulting
   commit always has the same identifier, written in `tests/e2e/live/SEED_SHA` and checked.
2. `git push --force` of this commit onto `refs/heads/main`.
3. Delete any other branch or tag of the remote repository.
4. Read back `git ls-remote`: `main` must equal `SEED_SHA`, otherwise failure.

Starting tree:

```text
.org/admins.yaml                 admins: etienne
.org/groups/dev.yaml             members: alice
.permissions                     "@all": read
README.md
dev/.permissions                 "@dev": write
dev/notes.md
dev/a-supprimer.md
direction/.permissions           inherit: false ; etienne: admin
direction/strategie.md           contains MARQUEUR_DIRECTION_7f3a
rh/confidentiel/.permissions     inherit: false ; etienne: admin
rh/confidentiel/salaires.md      contains MARQUEUR_SALAIRES_42
```

Identities: `alice` (writes in `dev/`), `bob` (read only), `etienne` (administrator).

**Setup:**

- Fake identity provider: `tests/e2e/oidc/mock-idp.py`, extended (§5.5); issuer
  `https://127.0.0.1:<port>`.
- Certificates: the container and `gfct` must trust both the authority of the fake
  provider and the public authorities (GitHub). The script builds two trust
  files, each = original authorities + test authority: one from the
  container's file (`/etc/ssl/certs/ca-certificates.crt`, extracted from the image), the other from that
  of the workstation. `SSL_CERT_FILE` points to it; setting it to the test authority alone would cut
  access to GitHub.
- Container: `docker run --network host` (the container must reach the fake provider on
  the loopback), with `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_CLI_CLIENT_ID=gfct-cd-e2e`,
  `GITHUB_REPO=https://github.com/gitfacet/git-acl-cd-e2e`, `GITHUB_TOKEN`, `PORT=18080`,
  `PUBLIC_URL=http://127.0.0.1:18080`, `SSL_CERT_FILE`. Wait for `/ready` at 200 (90 s).
- Login: `gfct auth login --url http://127.0.0.1:18080` for each identity, with a
  separate configuration folder (`GF_CONFIG_DIR`) and `BROWSER=tests/e2e/live/fake-browser.sh`,
  which follows the redirection with `curl` instead of a browser.

**Scenarios** (each "GitHub unchanged" is checked by a direct `git ls-remote` with the token):

| # | Action | Expected |
|---|---|---|
| L1a | `alice` clones through the gateway | `dev/` and `README.md` present; `direction/` and `rh/` absent from the tree, from `git log --all --name-only` and from `git rev-list --objects --all` |
| L1b | `alice` requests the hidden objects | `git cat-file -e` fails for the identifier of `strategie.md`, of `salaires.md` and of the `direction` and `rh` trees |
| L1c | `bob` clones | Same read view; `etienne` sees everything |
| L2a | `alice` pushes a commit that creates `direction/intrus.md` | `git-acl: refusé` refusal, GitHub unchanged |
| L2b | `bob` pushes a modification of `README.md` | Refusal (no write permission), GitHub unchanged |
| L2c | `alice` pushes a tag (`refs/tags/cd-live-tag`), `bob` creates a branch (`refs/heads/bob-branch`), `alice` creates then attempts to delete `refs/heads/autre`, and `etienne` deletes `refs/heads/autre` | Tag push and read-only branch creation refused (absent on GitHub); `alice`'s feature branch creation accepted with hidden directories (`direction/`, `rh/`, `.org/`, `.permissions`) intact; non-super-admin deletion refused; super-admin deletion accepted, leaving `main` at `SEED_SHA` |
| L2d | `alice` pushes a modification of `dev/.permissions` | Refusal (permission file), GitHub unchanged |
| L2e | `alice` pushes the deletion of `main` and a forced push | Refusal, GitHub unchanged |
| L3 | `alice` pushes three commits: creation of `dev/cd-live.md`, modification of `dev/notes.md`, deletion of `dev/a-supprimer.md` | Accepted. **Direct** administrator clone from GitHub: three new commits on top of `SEED_SHA`, author and message kept, files as expected; `git rev-parse HEAD:direction`, `HEAD:rh`, `HEAD:.org` and `HEAD:.permissions` identical to those of `SEED_SHA` |
| L4a | `alice` clones; an administrator commit modifies `README.md` directly on GitHub; `alice` pushes | Clean refusal (branch behind), the administrator commit is still the head of GitHub; after `git pull --rebase`, the push goes through and both commits are in the history |
| L4b | `alice` clones; an administrator commit modifies `direction/strategie.md` directly on GitHub; `alice` pushes | Accepted or cleanly refused; in both cases the administrator commit stays an ancestor of the head of GitHub and `HEAD:direction` is that of the administrator commit |
| L5 | `alice` and `bob` re-clone through the gateway | The commits of L3 and L4 are visible, the hidden folders still absent (same checks as L1a and L1b) |
| L6 | Search for the two markers in everything `alice` and `bob` received and in the gateway output seen by the client | No occurrence |

End: summary `cd-live : N/N scénarios OK` ("N/N scenarios OK"), non-zero exit code at the first observed failure,
then stop of the container. The final reset is done by the `if: always()` step.

### 5.4 Rules on `main` and `cd-dist`

`cd-dist` pushes directly to `main` (`chore(dist): publish dist/release … [skip ci]`). A
rule requiring a pull request or mandatory checks would break this step. The
rule set by `module.github` is therefore limited to forbidding the deletion and the history rewriting
of `main`. The pull request requirement is an option (`require_pull_request`,
default `false`) to enable only after having given the Actions bot a bypass right.

### 5.5 Two necessary code changes

- **`gfct` only trusts the embedded public authorities** (`reqwest` with the single
  option `rustls-tls`): it will refuse the certificate of the fake provider, whatever the
  value of `SSL_CERT_FILE`. Wave 2 adds the `rustls-tls-native-roots` option in
  `cli/Cargo.toml` (the one the gateway already uses). It is also useful to users
  behind a corporate proxy.
- **The fake provider only knows how to refresh a token.** It needs `GET /authorize`
  (immediate approval: redirection to `redirect_uri` with `code` and `state`; the identity
  comes from the `login_hint` parameter, otherwise from `MOCK_IDP_USER`) and the `authorization_code` exchange
  on `/oauth/token`, with check of the PKCE verifier (S256) and return of a token carrying
  `nonce`, `aud`, `email`, `email_verified`. The current behavior, used by
  `run-oidc-e2e.sh`, does not change.

## 6. SaaS platform

### 6.1 Overview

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

The staging and production roots use separate Railway projects. The staging root creates
`gitfacet-saas` with its default `staging` environment, while the prod root creates
`gitfacet-saas-prod` with its default `production` environment. Their private networks and
service names are therefore isolated, while the pipeline still applies staging before prod.

### 6.2 `infra/modules/railway` module

Inputs:

| Variable | Type | Role |
|---|---|---|
| `environment_id` | text | Target Railway environment |
| `gateway_image`, `web_image` | text | `ghcr.io/eltonio450/gitfacet-gateway-saas@sha256:…`, `ghcr.io/eltonio450/gitfacet-web@sha256:…` |
| `ghcr_pull_username`, `ghcr_pull_token` | text, secret | Pull of the private images |
| `web_domain`, `gateway_domain` | text | Custom domains |
| `gateway_variables`, `web_variables` | map | Visible variables |
| `gateway_secret_variables`, `web_secret_variables` | secret map | Variables never written into the state |
| `secrets_version` | text | To change in order to resend the secrets to Railway |
| `josh_pool_max_workers` | number (default 4) | Number of `josh-proxy` processes |
| `josh_cache_size_mb` | number (default 20,000) | Size of the volume |

Resources:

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
    GITFACET_CONTROL_URL  = "http://web.railway.internal:3000"
    JOSH_POOL_MAX_WORKERS = tostring(var.josh_pool_max_workers)
    JOSH_POOL_CACHE_DIR   = "/cache/josh"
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

Outputs:

| Output | Content |
|---|---|
| `dns_records` | Map ready for the `dns` module: for each domain, a CNAME (`name` = `host_label`, or `@` if it is empty; `data` = `dns_record_value`) and a TXT (`name` = `verification_host_label`, `data` = `verification_record_value`), `ttl = 600` |
| `service_ids` | Railway identifiers of `web` and `gateway` |
| `deployed_images` | The two applied digests (read by the pipeline for the rollback) |
| `internal_api_secret` | Shared secret (marked secret) |

Points of attention:

- **Private network**: the gateway calls the site through `http://web.railway.internal:3000`, in
  plain HTTP, without leaving the project. The site listens on `::`: old Railway environments
  only resolve this name in IPv6.
- **Volume and user**: Railway mounts a volume with `root` permissions, whereas
  the image runs under the `git` user (2001). `RAILWAY_RUN_UID=0` is the workaround
  documented by Railway. The alternative, in the hands of the gateway package, is an entry point that
  fixes the permissions then leaves `root`.
- **Format of the two records**: `verification_host_label` and `verification_record_value`
  are taken over as they are. The first apply in preproduction displays these values in the
  plan; if Railway expects a different form (full name rather than relative), the fix
  fits in one line in the computation of `dns_records`. The check of the verification step
  (§7.2) detects it: the domain does not move to "verified".
- **Domain limit**: 2 per service on the Hobby plan, 20 on Pro; only one is used per service.

### 6.3 `infra/modules/dns` module

Inputs: `zone` (`gitfacet.com`), `records` (map of `{ name, type, data, ttl }`, `ttl` by
default 600). Two validations: no CNAME on `@`; `ttl` between 600 and 86,400.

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

The `provider` block is in the root; the module receives it through
`providers = { restapi.godaddy = restapi.godaddy }`. Output: `record_ids`.

An already present record is taken over by
`tofu import 'module.dns.restapi_object.record["<key>"]' /zones/gitfacet.com/dns-records/<recordId>`.

### 6.4 `infra/modules/clerk` module

Inputs: `env_name`, `gateway_public_url`, `manage_instance_settings` (default `false`),
`jwt_template_name` (default `null`), `e2e_tenants` (map, empty default).

| Resource | Condition | Detail |
|---|---|---|
| `clerk_application_settings.this` | `manage_instance_settings` | `enable_organizations = true`. Unique per instance: a single root per Clerk instance enables it (`staging` for the test instance, `prod` for the production one). |
| `clerk_oauth_application.gfct` | always | `name = "gfct-<env>"`, `callback_url = "http://127.0.0.1/callback"`, `scopes = "openid profile email offline_access"`, `public = true`, `consent_screen_enabled = false`, `ignore_changes = [scopes]` (Clerk reorders the list) |
| `terraform_data.gfct_pkce` | always | Runs `clerk-oauth-app-ensure.sh` (§2.1) at creation and when the client changes |
| `clerk_jwt_template.git` | `jwt_template_name` defined | `lifetime = 3600`; fields `aud` = public address of the gateway, `email`, `email_verified`, `org_id` (templates `{{user.primary_email_address}}`, `{{user.email_verified}}`, `{{org.id}}`) |
| `clerk_organization.e2e`, `clerk_user.e2e`, `clerk_organization_membership.e2e` | one per entry of `e2e_tenants` | Accounts without password (`skip_password_requirement`), role `org:admin` |

Outputs: `gfct_client_id`, `oidc_discovery_url`, `e2e_org_ids`, `e2e_user_ids`.

The test instance is shared by the demo and preproduction: the token template is therefore
called `git-acl-staging` (and not `git-acl`). The site no longer reads it; the two-tenant end-to-end test
(`tests/e2e/run-saas-tenants.sh`) mints its tokens from it (`CLERK_GIT_JWT_TEMPLATE`, default `git-acl-staging`).

### 6.5 `infra/modules/github` module

Inputs: `repository`, `environment`, `reviewer_user_ids` (empty default), `environment_variables`,
`environment_secrets`, `manage_main_ruleset` (default `false`), `require_pull_request` (default `false`).

| Resource | Detail |
|---|---|
| `github_repository_environment.this` | `reviewers { users }` only if the list is not empty; `prevent_self_review = false` (a single developer: otherwise nobody can approve); `can_admins_bypass = false` |
| `github_repository_environment_deployment_policy.main` | Only `main` deploys |
| `github_actions_environment_variable.this` | Public addresses, OAuth client identifier, issuer |
| `github_actions_environment_secret.this` | Secrets specific to the environment |
| `github_repository_ruleset.main` | If `manage_main_ruleset`: deletion and history rewriting forbidden (§5.4) |

Each root has a `manage_github` variable (default `true`): at `false`, the module is not
called, which makes it possible to move forward before the creation of `INFRA_GITHUB_TOKEN`.

### 6.6 `staging` and `prod` roots

| | `staging` | `prod` |
|---|---|---|
| Site | `https://staging.gitfacet.com` | `https://gitfacet.com` (decision D1) |
| Gateway | `https://git-staging.gitfacet.com` | `https://git.gitfacet.com` |
| Clerk instance | test (`ins_3NFg8OEVXYDIxFN6EBaee3jfaoi`) | production (decision D4) |
| `OIDC_ISSUER` | `https://glorious-leech-9328.clerk.accounts.dev` | `https://clerk.gitfacet.com` |
| Clerk instance settings | managed here | managed here |
| Test organizations and accounts | `e2e-tenant-a`, `e2e-tenant-b` | none |
| GitHub environment | `staging`, without approval | `production`, approval by Antoine |
| GitHub App | `GitFacet Staging` (private) | `GitFacet` (public) |

Gateway variables: `IDENTITY_PROVIDER=oidc`, `OIDC_ISSUER`, `OIDC_CLI_CLIENT_ID`,
`OIDC_AUDIENCES` and `PUBLIC_URL` (public address of the gateway).

Site variables: `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `NEXT_PUBLIC_CLERK_SIGN_IN_URL=/sign-in`,
`NEXT_PUBLIC_CLERK_SIGN_UP_URL=/sign-up`, `GITACL_PUBLIC_URL`;
secrets: `CLERK_SECRET_KEY` and the five values of the GitHub App.

Clerk keys and DNS records of each instance: `infra/bootstrap/clerk-instance.sh apply <env>`
creates the Clerk application and its production instance from
`infra/bootstrap/clerk-instances.json`, then publishes `CLERK_SECRET_KEY`,
`NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `OIDC_ISSUER` and `CLERK_DNS_RECORDS` (the Clerk CNAMEs and
the `_dmarc` TXT record, read from Clerk's Platform API) to the GitHub environments. The `dns_clerk`
module of each root applies those records; `clerk-instance.sh verify <env>` then has Clerk check
them. Nothing is copied by hand (see `infra/README.md`, §7).

Root domain: as long as D1 is not settled, the plan of `prod` stops on the validation
"no CNAME on `@`", with this message. `infra/scripts/railway-domain-status.sh` displays the
record type that Railway really requests for an already created domain, which the
provider does not show.

### 6.7 What the infrastructure expects from the application packages

These elements do not exist yet in the repository; they are not within the remit of this package.

| Expected | Current state | Consequence |
|---|---|---|
| `gateway-saas` image: multi-repository gateway, reading `GITFACET_CONTROL_URL`, `INTERNAL_API_SECRET`, `JOSH_POOL_MAX_WORKERS`, `JOSH_POOL_CACHE_DIR` | `server/` only serves one repository (`GITACL_REPO`) | `cd-saas` reads the path of the Dockerfile from a variable; as long as it is missing, the pipeline stops at the build |
| Site compatible with an ordinary Postgres | `web/lib/server/db.ts` uses `@neondatabase/serverless`, which only talks to Neon | The site does not start on Railway's Postgres without this change |
| Routes `/api/github/callback` and `/api/github/webhook`, installation tokens | `getRepoToken` throws "not implemented" | The two-tenant tests on private repositories fail as long as this is not done |

## 7. Pipelines

### 7.1 `.github/workflows/infra-ci.yml`

Triggers: pull request touching `infra/**` or this file; push on `main` (same
paths); manual launch. Permissions: `contents: read`, `pull-requests: write`.
Concurrency: `infra-ci-${{ github.ref }}`, cancellation of outdated runs on pull
requests.

| Job | Content | Secrets |
|---|---|---|
| `static` | `tofu fmt -check -recursive infra`; for each root `tofu init -backend=false` then `tofu validate`; `shellcheck` on `infra/**/*.sh`; `jq -e . infra/github-app/manifest.json` | none |
| `security` | `trivy config --exit-code 1 --severity HIGH,CRITICAL infra` | none |
| `dry-run` | `bash infra/tests/dry-run.sh` (§9 of the specification) | none |
| `plan` (matrix `oss-demo`, `staging`, `prod`) | `create-tfstate-db.sh --print-only`, `tofu init`, `tofu plan -lock-timeout=5m -out=plan.bin`, summary published as a comment | all |

The `plan` job does not run for a request coming from an external fork of the repository
(`github.event.pull_request.head.repo.full_name == github.repository`): the secrets are not
available there. The plan of `prod` needs the production Clerk keys. It reads them from
a separate GitHub environment, `production-plan`, without human approval, which contains only
these keys: going through `production` would make each pull request wait for an approval.
Accepted trade-off: any branch of the repository can read these two keys in a workflow.

The images to plan are those already deployed (`tofu output -json deployed_images`), or a
placeholder value at the very first plan.

### 7.2 `.github/workflows/cd-saas.yml`

Triggers: `workflow_run` on successful `ci` on `main`; manual launch with the inputs
`gateway_image`, `web_image_staging`, `web_image_production` and `target` (redeployment
of existing digests, hence manual rollback). Concurrency: `cd-saas`, without cancellation. Permissions: `contents: read`,
`packages: write`, `actions: read`.

```text
build ──► deploy-staging ──► e2e-staging ──► deploy-production ──► verify-production
                                 │ failure                              │ failure
                                 ▼                                      ▼
                          rollback-staging                      rollback-production
```

| Job | Content |
|---|---|
| `build` | For `gateway-saas` and `web` (preproduction variant): build with `docker/build-push-action` (`push: false`, `load: true`), `docker login ghcr.io` with the workflow's token, `docker push ghcr.io/eltonio450/gitfacet-<name>:<tag>`, read of the digest, then proof that the image is **private**: an anonymous pull must be refused (otherwise failure). Outputs: the two references `…@sha256:…`. |
| `deploy-staging` (`staging` environment) | Notes the current digests (`tofu output`), then `tofu apply -auto-approve` with the new ones. The apply runs the migrations (pre-deployment command of the site) and waits for both deployments. |
| `e2e-staging` | `tests/e2e/smoke-deployed.sh` on both addresses; `railway-domain-status.sh` waits for a verified domain and a valid certificate (30 minutes at most, useful at the first setup); `tests/e2e/run-saas-tenants.sh` (below). |
| `rollback-staging` | If `e2e-staging` fails: `tofu apply` with the digests noted before. |
| `deploy-production` (`production` environment) | Waits for Antoine's approval, builds the production variant of the site from the same commit, then `tofu apply` of `prod` with **the gateway digest validated in preproduction** and that of the production site. |
| `verify-production` | `smoke-deployed.sh` on the production addresses. No test that writes. |
| `rollback-production` | If the verification fails: `tofu apply` with the previous digests. |

The site is built once per environment, the gateway only once. Next.js freezes
the `NEXT_PUBLIC_*` variables (including the Clerk public key, which differs between the two instances)
into the code at build time: one image of the site therefore cannot serve both
environments. Both variants come from the same commit and the same Dockerfile; only the
gateway is promoted byte for byte.

Switch: as long as the repository variable `SAAS_CD_ENABLED` is not `true`, `cd-saas`
ends right away with a simple announcement. Without this, each commit on `main`
would fail as long as the application packages of §6.7 are not delivered.

Migrations: `infra/scripts/migrate.sh`, copied into the site's image, runs before each
deployment, in the private network. It takes an advisory lock, creates the table
`schema_migrations` if needed and applies in order each file of `web/db/migrations/`
not yet recorded, one file per transaction. A failure makes the deployment fail: the old
version stays in service. A migration is not undone by an image rollback: it
must stay compatible with the previous version.

`tests/e2e/run-saas-tenants.sh` (preproduction only):

1. Reset by forced push of `gitfacet/e2e-tenant-a` and `gitfacet/e2e-tenant-b`
   (`CD_E2E_GITHUB_TOKEN`), with the same starting tree as §5.3 and a marker specific to
   each tenant. Same lock and same `if: always()` step as `cd-e2e-live`.
2. Token of each test account through `clerk-mint-git-token.sh`: creation of a session through
   the Clerk API (possible on a test instance only), then token of the `git-acl-staging` template.
3. Checks: each tenant clones its repository in filtered view; **neither can read nor write
   the other's repository** (404 or 403, never any content); allowed push and refused push for
   each, checked by direct clone; no marker of the other tenant in what is received.

If human approval is not available (decision D2), `deploy-production` is replaced
by a manual launch of `cd-saas` with the digests and the input `target: production`.

## 8. GitHub App

The manifest `infra/github-app/manifest.json` describes the production App: name `GitFacet`,
site `https://gitfacet.com`, OAuth callback and setup address
`https://gitfacet.com/api/github/callback`, notifications to
`https://gitfacet.com/api/github/webhook`, public, permissions `contents: write` and
`metadata: read`.

Two deliberate deviations from the request:

- **`default_events` is empty.** GitHub sends `installation` and `installation_repositories` to
  any App without subscription, and rejects a manifest that lists them ("Default events
  unsupported"). The site receives them anyway.
- **`request_oauth_on_install` is `false`.** At `true`, GitHub ignores the setup
  address; the two addresses being identical, the installation callback does arrive on
  `/api/github/callback`, with `installation_id` and `setup_action`.

Creation, one action per environment, through `infra/github-app/create-app.sh <staging|production>`:

1. The script prepares the manifest. Production: as is. Preproduction: name
   `GitFacet Staging`, addresses on `staging.gitfacet.com`, `public: false`. It adds
   `redirect_url: http://127.0.0.1:8765/created`.
2. It opens a local page that sends the manifest to
   `https://github.com/organizations/gitfacet/settings/apps/new?state=<random>` (field `manifest`).
3. Antoine clicks on "Create GitHub App". GitHub comes back to the local page with a `code`.
4. The script checks `state`, exchanges the code (`POST /app-manifests/{code}/conversions`, valid
   for one hour) and receives identifier, private key, notification secret, client identifier and
   client secret.
5. It writes these five values into the secrets of the corresponding GitHub environment
   (`gh secret set --env`), without displaying them, then displays the installation address of the App.

The addresses of the production manifest follow decision D1: if the site moves to
`www.gitfacet.com`, the four addresses of the manifest change before creation.

## 9. Consistency with `tests/ci/verify-dist-and-workflows.sh`

The script checks all the files of `.github/workflows/`. Current rules and compliance by
the new workflows:

| Rule | Compliance |
|---|---|
| `actionlint` passes on all workflows | To check for the three new ones |
| `ci.yml`, `cd-dist.yml`, `cd-railway.yml` exist | None is renamed |
| Any artifact download with `run-id` requires `permissions.actions: read` at workflow level | `cd-e2e-live`, `cd-railway` and `cd-saas` declare it |
| Any `docker/build-push-action` step has `push: false` | Choice C6: `cd-saas` pushes through `docker push` |
| `cd-dist`: `contents: write` and `include-hidden-files: true` | `cd-dist.yml` is not modified |
| `ci.yml`: `e2e-core` and `e2e-oidc-cli` install Rust | `ci.yml` loses nothing |

Rules added by wave 2 (the script becomes stricter, never looser):

1. `cd-e2e-live.yml`: concurrency group `cd-e2e-live-github`, `cancel-in-progress: false`,
   an `if: always()` step containing `--reset-only`.
2. `cd-railway.yml`: its `workflow_run` cites `cd-e2e-live`; it no longer references
   `secrets.RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID` nor `RAILWAY_ENVIRONMENT_ID`.
3. No `docker push` to anything other than `ghcr.io/` in a workflow.
4. `cd-saas.yml`: the production jobs declare `environment: production`.
5. The settings of the `gateway` service of `infra/envs/oss-demo` equal those of
   `dist/railway/railway.toml` (health path, timeout, restart policy, attempts).
6. `infra/github-app/manifest.json`: valid JSON, empty `default_events`, `public` true,
   permissions exactly `contents: write` and `metadata: read`.

## 10. Known limits

| Limit | Effect | Countermeasure |
|---|---|---|
| `lachieh/railway` is at `0.1.0` | Risk of regression at the first version upgrade | Exact version, versioned lock file, plan on each pull request; the module's interface does not depend on the provider |
| The community provider assumes a CNAME and does not return the requested type | Root domain not handled | Explicit validation and status script (§6.6) |
| GoDaddy: no CNAME at the root | `gitfacet.com` cannot point to Railway | Decision D1 |
| Clerk without platform key | Production domain and its DNS records outside OpenTofu | `clerk_dns_records` variable filled once |
| Clerk provider: neither `redirect_uris` nor `pkce_required` | Incomplete OAuth client at creation | Verified complement script (§2.1) |
| GitHub concurrency: only one pending run per group | An intermediate run can be replaced before starting | Acceptable: the last commit is always tested; remote lock in addition |
| Three chained workflows at most | No fourth link after `cd-railway` | Verification integrated into the deployment |
| Railway: no refusal of a concurrent apply | Two simultaneous applies overwrite each other | State lock and concurrency groups |
| Private repository on a personal account | Human approval and rules subject to the GitHub plan | Decision D2 |
| Minimum DNS caching duration of 600 s and certificate issuance | First setup from 10 minutes to one hour | 30-minute wait in the verification, rerun without side effects |
