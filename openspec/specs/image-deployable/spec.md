# image-deployable — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/image-deployable/spec.md`, consolidated on December 9, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) and the scenarios of [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md). The variable names follow the code (`server/README.md`) and no longer the names proposed in the MVP proposal (`UPSTREAM_REPO_URL`, `UPSTREAM_TOKEN`, `OIDC_CLIENT_ID`/`OIDC_CLIENT_SECRET`). Packaging: `dist/` (ADR-004).

## Purpose

Define the single container image that delivers the git-acl MVP: what it contains, how it is configured (according to the chosen identity provider, `oidc` or `dev`, `identite` capability), when it stops and when it waits, how a platform (Railway, Docker) knows it is alive and ready, what it keeps, how it maintains josh-proxy and what it logs; and what the deployment must set on the upstream repository for its guarantees to hold.

A "branch rule" (*ruleset* at GitHub) is a setting of the GitHub repository that restricts who can write on a branch; its "bypass list" names the only actors that escape it. An "administrator of the GitHub repository" is an account that has the administration role on the repository (or the owner role of the organization) at GitHub; they can modify or disable the rule.

Terms: an "image" is the package that is deployed; an "instance" is a running copy. The "digest" of an image is its fingerprint, which designates an exact and immutable version. amd64 and arm64 are the two targeted processor families (Intel/AMD servers, and ARM chips such as recent Macs). An "unprivileged process" runs without the system's administrator rights. The "liveness check endpoint" says whether the process answers; the "readiness check endpoint" says whether it can serve Git operations. josh-proxy is the software placed behind the gateway that computes the filtered views. The "upstream token" is the service token that gives access to the GitHub repository. A "pack file" is a file in which Git stores compressed objects. HTTP codes cited: 200 success, 503 service unavailable.

## Requirements

### Requirement: Content of the image
The image SHALL contain the git-acl gateway, josh-proxy at version `r26.08.28` designated by its digest, unmodified, and git at a pinned version, written in the startup log (move detection depends on it). It MUST be published for amd64 and arm64 under the same name; all the base images MUST be designated by their digest. An upgrade of git SHALL be tested before being put into service.

#### Scenario: same image on two architectures
- **WHEN** the image is run on an amd64 server then on an arm64 Mac
- **THEN** both instances start, and the josh-proxy version written in the startup log is `r26.08.28` in both cases
- **AND** the git version written in the startup log is the same in both cases, the one pinned in the image

### Requirement: Unprivileged process
All the processes of the image MUST run under a non-administrator user, without any additional system capability, and the image MUST work with a read-only file system except for the temporary folder `/tmp`.

#### Scenario: container user
- **WHEN** one runs `docker run --read-only --tmpfs /tmp …` (read-only file system, with an in-memory `/tmp` folder as the only writable one) then lists the processes
- **THEN** no process runs under the `root` user and the instance becomes ready

### Requirement: A single exposed port
The gateway SHALL listen on the address given by `GITACL_LISTEN` (default `0.0.0.0:8080`), on all interfaces. josh-proxy MUST listen only on the container's local interface (`127.0.0.1`) and never be reachable from outside.

#### Scenario: josh unreachable from outside
- **GIVEN** an instance started with `GITACL_LISTEN=0.0.0.0:8080`
- **WHEN** one lists from outside the container the ports open on its address
- **THEN** only port 8080 answers

### Requirement: Hardened josh-proxy
josh-proxy MUST be started with `uploadpack.allowAnySHA1InWant`, `uploadpack.allowReachableSHA1InWant` and `uploadpack.allowTipSHA1InWant` set to `false`, imposed through the environment variables `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>` (variables that Git reads as settings, before any configuration file). Otherwise these three settings allow obtaining a hidden object by its identifier.

#### Scenario: hardened setting checked (12)
- **WHEN** the `tests/phase0/` suite runs scenario 12 against josh-proxy as the image starts it
- **THEN** the request for a hidden object by its identifier is refused

### Requirement: Maintenance of josh's internal repository
The gateway MUST repack live the pack files of each managed josh-proxy workspace (in the default
`/tmp/josh-data` cache) as soon as they reach 20, with a margin below the limit of 32 beyond
which every push fails (scenario 19), without stopping josh or changing the view identifiers,
using the verified command cited in `tests/phase0/README.md`. `git repack -a -d` without `--cruft`,
which deletes unreferenced objects, MUST NOT be run: it corrupts this repository.

#### Scenario: repack threshold
- **GIVEN** josh's internal repository has 19 pack files
- **WHEN** a clone adds a twentieth one
- **THEN** the gateway starts the repack, and only one pack file remains afterwards

#### Scenario: long series of pushes on one instance
- **GIVEN** a new instance
- **WHEN** 45 acceptable pushes and 45 clones are chained through the gateway on this same instance
- **THEN** all the pushes succeed, without the josh-proxy error `The slotmap turned out to be too small with 32 entries`

#### Scenario: repack without effect on the views (19)
- **GIVEN** josh's internal repository has 34 pack files and clones are in progress
- **WHEN** the gateway starts the repack
- **THEN** a single pack file remains, the clones in progress succeed, the view heads keep their identifiers and the next push succeeds

### Requirement: Repacking never concurrent with a push
The repack of josh-proxy's internal repository and the forwarding of a push to josh-proxy MUST exclude each other on an instance, through a lock: a repack waits for the end of the pushes being forwarded, and a push waits for the end of the repack in progress. Live repacking is only verified during clones (scenario 19), not during pushes.

#### Scenario: push arrived during a repack
- **GIVEN** the gateway has started a repack
- **WHEN** bob's authorized push is ready to be forwarded to josh-proxy
- **THEN** the forwarding waits for the end of the repack, then the push succeeds

#### Scenario: simultaneous pushes around a repack
- **GIVEN** an instance whose josh internal repository has 19 pack files
- **WHEN** ten people push authorized changes on different folders at the same time
- **THEN** no push fails because of the repack: each one is accepted, or refused with the code `amont` because `main` has changed

### Requirement: Mandatory variables
The instance MUST always require `GITACL_REPO` (path of the upstream repository on the Git server that josh-proxy relays, for example `acme/company-brain`). With the `oidc` identity provider (`identite` capability), it MUST also require `OIDC_ISSUER` (issuer, in https), `OIDC_AUDIENCES` (accepted values for the token's `aud` recipient, separated by commas) and `ORG_DOMAIN` (domain of the accepted emails, in lowercase). A private upstream repository requires `GITACL_UPSTREAM_TOKEN` (upstream token).

#### Scenario: mandatory variable missing
- **GIVEN** `IDENTITY_PROVIDER` is not defined and `ORG_DOMAIN` is not defined
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and a message that names `ORG_DOMAIN`

#### Scenario: E2E suite instance in dev
- **GIVEN** `IDENTITY_PROVIDER=dev` and `GITACL_REPO` defined, no `OIDC_*` variable nor `ORG_DOMAIN`
- **WHEN** the container starts
- **THEN** the instance starts, with the warning of the `dev` provider (`identite` capability)

### Requirement: Optional variables
The instance SHALL accept `GITACL_LISTEN` (listening address, default `0.0.0.0:8080`),
`GITACL_BRANCH` (default `main`), `GITACL_JOSH_URL` (external josh-proxy for composed mode,
unset by default), `JOSH_POOL_CACHE_DIR` (managed cache, default `/tmp/josh-data`),
`JOSH_POOL_MAX_WORKERS` (default `1`), `JOSH_PROXY_BIN`, `JOSH_REMOTE`, `GITACL_STATE_DIR`
(temporary working folder), `GITACL_UPSTREAM_USER` (default `x-access-token`),
`IDENTITY_PROVIDER` (`oidc` or `dev`, default `oidc`) and, with `oidc` only: `OIDC_ORG_ID` (only
accept the tokens of this organization, Clerk), `OIDC_CLI_CLIENT_ID` (public OAuth client of the
`gfct` CLI, advertised by the discovery), `OIDC_CLI_CLIENT_SECRET` (non-confidential secret of a
"desktop application" client, published as is) and `PUBLIC_URL` (public address, `resource` field
of the discovery). With `dev`, any `OIDC_*` or `ORG_DOMAIN` variable MUST stop the startup
(`identite` capability).

#### Scenario: OIDC_* variable refused in dev
- **GIVEN** `IDENTITY_PROVIDER=dev` and `OIDC_ISSUER=https://accounts.google.com` defined
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and a message that cites `OIDC_ISSUER`

#### Scenario: CLI client advertised
- **GIVEN** `IDENTITY_PROVIDER=oidc` and `OIDC_CLI_CLIENT_ID=gfct-cli`
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the response contains `gitfacet_cli_client_id` equal to `gfct-cli` (`identite` capability)

### Requirement: Configuration error versus network outage
A configuration error (missing or malformed variable, non-https address, advertised issuer different from the configured issuer) MUST stop the process with a non-zero code and a message `configuration invalide : …` ("invalid configuration: …") that lists all the errors, without any secret value. A network outage (identity provider or upstream repository unreachable) MUST NOT stop the process: `/ready` and the Git requests that depend on it answer HTTP 503, and the gateway retries.

#### Scenario: non-https address
- **GIVEN** the `oidc` provider is active and `OIDC_ISSUER=http://idp.acme.test`
- **WHEN** the container starts
- **THEN** it stops with a message that says that `OIDC_ISSUER` must be in https

#### Scenario: several errors without a secret
- **GIVEN** the `oidc` provider is active, `GITACL_UPSTREAM_TOKEN` is `ghp_secret123` and `ORG_DOMAIN` and `OIDC_AUDIENCES` are missing
- **WHEN** the container starts
- **THEN** the message cites `ORG_DOMAIN` and `OIDC_AUDIENCES`, and `ghp_secret123` does not appear in the output

#### Scenario: upstream repository unreachable at startup
- **GIVEN** GitHub does not answer
- **WHEN** the container starts
- **THEN** the process stays alive, `/healthz` answers HTTP 200 and `/ready` HTTP 503, then `/ready` switches to HTTP 200 without a restart when GitHub answers

### Requirement: Liveness check endpoint
`GET /healthz` SHALL answer HTTP 200 as soon as the gateway process answers, without authentication, without a body and without depending on any external service.

#### Scenario: identity provider unavailable
- **GIVEN** a started instance, then the identity provider becomes unreachable
- **WHEN** the platform calls `/healthz`
- **THEN** the response is HTTP 200

### Requirement: Readiness check endpoint
`GET /ready` SHALL answer HTTP 200 only if: josh-proxy answers locally with the three hardened settings, with `oidc`, the issuer's discovery and keys are loaded, and the upstream repository answers with the upstream token and contains `main`. Otherwise HTTP 503. The host's probes do not send credentials: `/ready` and `/healthz` are therefore public and MUST only return the response code, without a version, issuer or upstream repository state. The details go into the log, without secrets.

#### Scenario: upstream token revoked
- **GIVEN** the upstream token has been revoked on GitHub
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body, and the log says `dépôt amont : refusé (401)` ("upstream repository: refused (401)")

#### Scenario: instance ready
- **WHEN** all the checks succeed
- **THEN** `/ready` answers HTTP 200 without details, and the log says `josh-proxy r26.08.28`, with `oidc` the issuer, and `dépôt amont : ok` ("upstream repository: ok")
- **AND** with `dev`, the startup log also contains a JSON line that carries `fournisseur` set to `dev` and the full warning of the `dev` provider (`identite` capability)

### Requirement: Served addresses
With any provider, the gateway SHALL serve `GET /` and `HEAD /` with a public, repository-neutral landing response, `GET /healthz`, `GET /ready` and, for the repository, `GET /<repository>.git/info/refs?service=git-upload-pack` or `?service=git-receive-pack`, `POST /<repository>.git/git-upload-pack` and `POST /<repository>.git/git-receive-pack`. With `oidc` only, it SHALL also serve `GET /.well-known/oauth-protected-resource` (discovery for the CLI, `identite` capability). No web sign-in page is served: sign-in goes through the `gfct` CLI. Any other address MUST receive HTTP 404 (under `/<repository>.git`, after authentication).

#### Scenario: unknown address
- **WHEN** one calls `GET /admin` without credentials
- **THEN** the response is HTTP 404

#### Scenario: gateway origin landing response
- **WHEN** one calls `GET /` without credentials
- **THEN** the response is HTTP 200 with a repository-neutral GitFacet gateway message
- **AND** no tenant, repository, identity or upstream detail is included

#### Scenario: gateway origin HEAD probe
- **WHEN** one calls `HEAD /` without credentials
- **THEN** the response is HTTP 200 with the same headers as the landing response and no response body
- **AND** no tenant, repository, identity or upstream detail is accessed

#### Scenario: no discovery with dev
- **GIVEN** the `dev` provider is active
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the response is HTTP 404
- **AND** `GET /ready` behaves as with `oidc`

### Requirement: No caching of responses
Every response of the gateway MUST carry `Cache-Control: no-store, private` and `Vary: Authorization`. The first header forbids any browser, proxy or intermediate cache from keeping the response; the second says that the response depends on the credentials sent, so that a response made for one person is not valid for another. The same address indeed returns a different content depending on the person.

#### Scenario: headers of a read
- **WHEN** bob runs `git fetch`
- **THEN** each HTTP response of the gateway carries `Cache-Control: no-store, private` and `Vary: Authorization`

### Requirement: No durable state
The instance MUST NOT use a database, a persistent volume or an external cache. It SHALL only write into the temporary folder, whose loss at restart has no functional consequence, and several instances SHALL be able to serve at the same time. Without a volume (Railway by default), this folder is lost at each restart: the first following clone rebuilds josh's cache.

#### Scenario: operations spread over two instances
- **GIVEN** two new instances behind the same address
- **WHEN** bob clones on the first one then runs `git fetch` on the second one
- **THEN** the fetch receives no commit and `origin/main` keeps the same identifier

#### Scenario: first clone after starting from scratch (11)
- **GIVEN** an instance that has just started with an empty temporary folder
- **WHEN** alice clones
- **THEN** the clone succeeds without any other action

### Requirement: Confined upstream token
The upstream token MUST only be used between the instance and the upstream repository: never returned to a client, never written in the log, an error message or a `/ready` response. The credentials sent by a client MUST NOT be forwarded to the upstream repository.

#### Scenario: upstream repository error
- **GIVEN** the upstream repository refuses a push by bob
- **WHEN** the gateway relays the refusal
- **THEN** neither the response to bob nor the log contain the upstream token, and the upstream repository only saw the upstream token

### Requirement: Write on main reserved to the gateway
The upstream repository MUST carry an active branch rule on `main` that blocks its update, deletion and forced write, requires a linear history, and only exempts the identity with which the gateway writes to the upstream. Without it, the guarantees of push control do not hold. Read access to the GitHub repository MUST be restricted separately to the super-admins and to this identity: the rule does not limit reading.

#### Scenario: direct push by a super-admin
- **GIVEN** the branch rule is active on `main`
- **WHEN** etienne, administrator of the GitHub repository, pushes a commit on `main` with his own GitHub account, without going through the gateway
- **THEN** GitHub refuses the push and `main` is unchanged

#### Scenario: push through the gateway
- **GIVEN** the branch rule is active on `main`
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md` through the gateway
- **THEN** the push is accepted, since the gateway writes with the exempted identity

#### Scenario: modification through the web interface or merge of a pull request
- **GIVEN** the branch rule is active on `main`
- **WHEN** an administrator of the repository modifies a file of `main` in GitHub's web interface, or merges a pull request into `main`
- **THEN** GitHub refuses the write (to be confirmed by a real test on GitHub.com, which GitHub's documentation does not settle)

### Requirement: Order of putting into service
Putting a repository into service SHALL follow this order: (1) a super-admin makes directly on GitHub the migration commit that adds `.org/` and the `.permissions`; (2) an administrator of the repository enables the branch rule of `main`; (3) the gateway starts. After step 2, every write on `main` MUST go through the gateway: no pull request merged on GitHub, no robot or continuous integration that writes directly.

#### Scenario: robot that wrote directly
- **GIVEN** a continuous integration pushed every night a generated file on `main` with a GitHub token
- **WHEN** it pushes after step 2
- **THEN** GitHub refuses its push; to continue, it must push through the gateway (agent accounts are outside the scope of the MVP, ADR-001)

#### Scenario: already used repository
- **GIVEN** a repository used for months, without any permission file
- **WHEN** it is put into service in this order
- **THEN** its history prior to the migration commit is invisible through the gateway (`vue-filtree` capability, requirement "Invalid permissions states in the history")

### Requirement: Emergency procedure on the upstream repository
After putting into service, a direct write on GitHub SHALL remain exceptional and follow this procedure: an administrator of the GitHub repository deliberately disables the branch rule, makes the fix directly on GitHub, then re-enables the rule. What is written in the meantime escapes all the push checks; the documentation MUST say so, with GitHub's means to notice it afterwards (version history of the rule, audit log).

#### Scenario: no real super-admin left
- **GIVEN** `.org/users.yaml` no longer has any entry that a real person can sign in with as a super-admin (`admin: true` on a wrong `sub` or email)
- **WHEN** an administrator of the GitHub repository lifts the rule, fixes `.org/users.yaml` on GitHub, then re-enables the rule
- **THEN** etienne becomes super-admin again at the next operation, and every write goes through the gateway again

#### Scenario: invalid permission file at the head
- **GIVEN** the gateway answers HTTP 503 to everyone because an invalid permission file is at the head of `main`, and therefore also refuses every push
- **WHEN** an administrator of the repository applies the procedure to fix this file
- **THEN** the gateway serves the views again from the next operation

### Requirement: Minimal log
The instance SHALL write one structured line per operation on the standard output: date, active identity provider (`oidc` or `dev`), identifier or `anonyme` (anonymous), operation (`lecture` (read), `push`, `contrôle` (check)), result, HTTP code, duration, and for a push the upstream heads before and after and the refusal codes. It MUST NOT write any token, file content, path or commit message in it.

#### Scenario: refused push logged
- **WHEN** bob pushes `rh/direction/notes.md` and receives a `non-autorise` refusal
- **THEN** the log contains a line with `bob`, `push`, `refusé` (refused), the code `non-autorise`, and does not contain `rh/direction/notes.md`


### Requirement: Private image built from dist/
The production image SHALL be built from `dist/Dockerfile` of the private repository, and MUST NOT be published on a public registry. It can be built directly by the host (Railway) or pushed to a private registry. The test suites (`tests/`) build their own images from the same sources, without depending on a published image. Decision: [ADR-004](../../../docs/adr/ADR-004-packaging-docker-railway.md).

#### Scenario: no public image
- **WHEN** one searches for the gateway image on a public registry (Docker Hub, public GHCR)
- **THEN** it is not found; the only way to obtain it is to build `dist/Dockerfile` or to have access to the private registry

### Requirement: Continuous deployment to Railway
The Railway deployment SHALL use the image of `dist/Dockerfile` with `IDENTITY_PROVIDER=oidc`, with a real OIDC issuer (`OIDC_ISSUER`, `OIDC_AUDIENCES`, `ORG_DOMAIN`, `OIDC_CLI_CLIENT_ID`), `PUBLIC_URL` in https and a real GitHub upstream repository (`GITACL_REPO`, `GITACL_UPSTREAM_TOKEN`). A Railway instance MUST NOT run in `dev`. Secrets MUST be variables of the host, never files of the repository. The traffic switch SHALL wait for `GET /ready` = 200 (`image-deployable` capability, "Readiness check endpoint").

#### Scenario: deployment of a new version
- **GIVEN** a commit merged on `main` that modifies `server/`
- **WHEN** the continuous deployment runs
- **THEN** Railway builds `dist/Dockerfile`, starts the new instance, waits for `/ready` = 200, then switches the traffic

#### Scenario: dev configuration refused in production
- **WHEN** someone sets `IDENTITY_PROVIDER=dev` on the Railway service that has `OIDC_*` variables
- **THEN** the new instance refuses to start (`identite` capability, "dev provider never implicit") and the old one keeps serving
