# image-deployable — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/image-deployable/spec.md`, consolidated on December 9, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) and the scenarios of [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md). The variable names follow the code (`server/README.md`) and no longer the names proposed in the MVP proposal (`UPSTREAM_REPO_URL`, `UPSTREAM_TOKEN`, `OIDC_CLIENT_ID`/`OIDC_CLIENT_SECRET`). Packaging: `dist/` (ADR-004).

## Purpose

Define the single container image that delivers the git-acl MVP: what it contains, how it is configured (according to the chosen identity provider, `oidc` or `dev`, `identite` capability), when it stops and when it waits, how a platform (Railway, Docker) knows it is alive and ready, what it keeps, how it maintains josh-proxy and what it logs; and what the deployment must set on the upstream repository for its guarantees to hold.

A "branch rule" (*ruleset* at GitHub) is a setting of the GitHub repository that restricts who can write on a branch; its "bypass list" names the only actors that escape it. An "administrator of the GitHub repository" is an account that has the administration role on the repository (or the owner role of the organization) at GitHub; they can modify or disable the rule.

Terms: an "image" is the package that is deployed; an "instance" is a running copy. The "digest" of an image is its fingerprint, which designates an exact and immutable version. amd64 and arm64 are the two targeted processor families (Intel/AMD servers, and ARM chips such as recent Macs). An "unprivileged process" runs without the system's administrator rights. The "liveness check endpoint" says whether the process answers; the "readiness check endpoint" says whether it can serve Git operations. josh-proxy is the software placed behind the gateway that computes the filtered views. The "upstream token" is the service token that gives access to the GitHub repository. A "pack file" is a file in which Git stores compressed objects. HTTP codes cited: 200 success, 503 service unavailable.

V1 is a thin gateway in front of the configured Git remote. GitHub remains the source of truth for upstream history and signed commits. Direct GitHub access, a second remote, or an upstream branch-ruleset bypass is the customer's responsibility and is outside the gateway guarantee. Secret rotation follows GitHub's standard revoke-and-replace practice. GPG/SSH signature verification, historical GDPR author scrubbing and an in-product approval workflow are outside V1. Governance is kept in `.permissions` and `.org/` files. Read and operator audit logs and indirect side-channel leakage follow the GitHub baseline. Pre-existing upstream symlinks, submodules and unsafe filenames are outside the gateway's historical scope.

## Requirements

### Requirement: Content of the image
The image SHALL contain the git-acl gateway, josh-proxy at version `r26.08.28` designated by its digest, unmodified, and git at a pinned version, written in the startup log (move detection depends on it). It MUST be published for amd64 and arm64 under the same name; all the base images MUST be designated by their digest. An upgrade of git SHALL be tested before being put into service.

#### Scenario: same image on two architectures
- **WHEN** the image is run on an amd64 server then on an arm64 Mac
- **THEN** both instances start, and the josh-proxy version written in the startup log is `r26.08.28` in both cases
- **AND** the git version written in the startup log is the same in both cases, the one pinned in the image

### Requirement: Unprivileged process
All the processes of the OSS image MUST run under a non-administrator user, without any additional system capability, and the image MUST work with a read-only file system except for the temporary folder `/tmp`.

The SaaS image starts as root just long enough to prepare its volume (Railway volumes are mounted as root): `entrypoint.sh` MUST only create `/cache/josh`, `/cache/reference`, and the state folder, give them to the `git` user (UID 2001) if they do not already belong to it, then drop its privileges before launching anything else. Once started, processes of the SaaS image MUST NOT run as root; it MUST work with `--cap-drop=ALL` plus only the `CHOWN`, `SETUID` and `SETGID` capabilities, and no binary of the image SHALL keep a setuid or setgid bit.

#### Scenario: container user
- **WHEN** the OSS image is run with `docker run --read-only --tmpfs /tmp …` (read-only file system, with an in-memory `/tmp` folder as the only writable location) then the processes are listed
- **THEN** no process runs under the `root` user and the instance becomes ready

#### Scenario: SaaS image after dropping privileges
- **GIVEN** the SaaS image run with `--cap-drop=ALL --cap-add=CHOWN --cap-add=SETUID --cap-add=SETGID --security-opt=no-new-privileges:true`
- **WHEN** the instance is ready and the processes are listed
- **THEN** process no. 1 is `tini` and all processes, including `gitfacet-saas`, run as UID 2001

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
The maintenance of the reference repository (repack, pruning of unreachable objects) and the write of a push MUST exclude each other on an instance, through the per-repository write lock: a maintenance waits for the end of the write in progress, and a write waits for the end of the maintenance. Pushes are no longer forwarded to josh-proxy; the repack of josh-proxy's internal repository only runs alongside reads (scenario 19).

#### Scenario: push arrived during a repack
- **GIVEN** the gateway has started a maintenance of the reference repository
- **WHEN** bob's authorized push is ready to be written
- **THEN** the write waits for the end of the maintenance, then the push succeeds

#### Scenario: simultaneous pushes around a repack
- **GIVEN** a maintenance of the reference repository is due
- **WHEN** eight people push authorized changes on mutually invisible folders at the same time (within `GITACL_MAX_CONCURRENT_PUSHES=8`)
- **THEN** no push fails because of the maintenance: each one is accepted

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
A configuration error (missing or malformed variable, non-https address, advertised issuer different from the configured issuer) MUST stop the process with a non-zero code and a message `invalid configuration: …` that lists all the errors, without any secret value. A network outage (identity provider or upstream repository unreachable) MUST NOT stop the process: `/ready` and the Git requests that depend on it answer HTTP 503, and the gateway retries.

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
`GET /ready` SHALL answer HTTP 200 only if every condition of `"Readiness conditions"` holds; otherwise HTTP 503. The host's probes do not send credentials: `/ready` and `/healthz` are therefore public and MUST only return the response code, without a version, issuer or upstream repository state. The details go into the log, without secrets. Timing, freshness, connection-ceiling exclusion, and probe-cap rules are governed by `"Readiness answered from memory"`, `"Readiness refresh time limit"`, and `"Public probe endpoints"`.

#### Scenario: upstream token revoked
- **GIVEN** the upstream token has been revoked on GitHub
- **WHEN** the platform calls `/ready` after any prior successful action head check is older than `GITACL_READY_CHECK_SECS=10` (or after an action head check fails with HTTP 401)
- **THEN** the response is HTTP 503 with an empty body, and the log records the upstream refusal reason (HTTP 401) without any secret

#### Scenario: instance ready
- **WHEN** all the checks succeed
- **THEN** `/ready` answers HTTP 200 without details, and the log records that hardened josh-proxy, the configured identity provider (with `oidc`, the issuer), and the upstream repository check succeeded, without secrets
- **AND** with `dev`, the startup log also carries the `IDENTITY_PROVIDER=dev` warning (`identite` capability)

#### Scenario: ready under push load
- **GIVEN** the instance processes as many pushes as allowed and other pushes are being refused, with a head check from within `GITACL_READY_CHECK_SECS` (or a responsive upstream)
- **WHEN** the platform calls `/ready` every 0.5 s
- **THEN** each answer comes in less than 1 s (never queued behind pushes, and reusing the shared check)

### Requirement: Served addresses
With any provider, the gateway SHALL serve `GET /` and `HEAD /` with a public, repository-neutral landing response, `GET /healthz`, `GET /ready`, `GET /status` ("Operator status") and, for the repository, `GET /<repository>.git/info/refs?service=git-upload-pack` or `?service=git-receive-pack`, `POST /<repository>.git/git-upload-pack` and `POST /<repository>.git/git-receive-pack`, plus the address of "Discovery address with oidc". No web sign-in page is served: sign-in goes through the `gfct` CLI. Any other address MUST receive HTTP 404 (under `/<repository>.git`, after authentication).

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
The OSS image (`dist/Dockerfile`) MUST NOT require a database, a persistent volume, or an external cache: its reference repository (defaulting to `<GITACL_STATE_DIR>/reference` when `GITACL_REFERENCE_DIR` is unset) and josh-proxy cache live in the rebuildable temporary working folder (`<GITACL_STATE_DIR>` / `/tmp`), whose loss on restart has no functional consequence, and several OSS instances SHALL be able to serve the same upstream repository at the same time, coordinated solely by conditional upstream writes.

The SaaS image (`dist/Dockerfile.saas`), preserving the `saas-josh-pool` exception, mounts a single encrypted-at-rest persistent Railway Volume at `/cache`, holding `/cache/josh` (`JOSH_POOL_CACHE_DIR`) for each workspace's josh cache and `/cache/reference/<tenant>.git` (`GITACL_REFERENCE_DIR=/cache/reference`, mode `0700`, owned by UID 2001, outside `josh-pool`'s `/cache/josh` LRU disk-reclamation scope) for reference repositories, while `GITACL_STATE_DIR=/tmp/git-acl` remains ephemeral for transient push working repositories (`SEC-03`), and the `web` control plane keeps its data in Postgres. The volume MUST remain strictly rebuildable working/cache state: **it MUST NOT hold any token or secret**, at each startup any retained local reference copy MUST be strictly re-synchronized and reset to GitHub's refs (and rebuilt from scratch if missing, empty, or invalid) before `/ready` returns 200, and losing the volume has no correctness consequence (only forfeiting warm startup speed). Because a Railway Volume cannot be shared across replicas, Stage 1 deploys one vertically scaled Railway `gateway` instance (`dist/Dockerfile.saas`), while rolling deploys and stateless conditional-write instances remain safe.

Production SHALL use Railway only; Hetzner VMs are out of scope. A push SHALL be confirmed only once the upstream accepted it.

#### Scenario: Railway volume is disposable
- **GIVEN** the Railway Volume is empty or its rebuildable files are lost
- **WHEN** the gateway starts
- **THEN** it rebuilds the reference repository and josh-proxy cache from the upstream before `/ready` returns 200, with no loss of confirmed upstream commits

#### Scenario: SaaS image after loss of the volume
- **GIVEN** an instance of the SaaS image (`dist/Dockerfile.saas`) whose Railway Volume (`/cache`, holding `/cache/josh` and `/cache/reference`) is new and empty
- **WHEN** alice clones her organization's repository after startup completes
- **THEN** the clone succeeds without any other action, and the volume contains only rebuildable josh caches and reference repositories (no token or secret file)

#### Scenario: operations spread over two instances
- **GIVEN** two fresh instances of the OSS image behind the same address
- **WHEN** bob clones on the first one then runs `git fetch` on the second one
- **THEN** the fetch receives no commit and `origin/main` keeps the same identifier

#### Scenario: first clone after starting from scratch (11)
- **GIVEN** an instance that has just started with an empty temporary folder
- **WHEN** alice clones
- **THEN** the clone succeeds without any other action

#### Scenario: restart right after an accepted push
- **GIVEN** bob's push was accepted
- **WHEN** the instance restarts and loses its temporary folder
- **THEN** bob's commit is on `main` of the upstream repository and in the next clone

### Requirement: Confined upstream token
The upstream token MUST only be used between the gateway and the upstream repository: never returned to a client, never written in the log, an error message or a `/ready` response, and never given to josh-proxy, whose upstream is the gateway's internal service (`reference-repository` capability). The credentials sent by a client MUST NOT be forwarded to the upstream repository.

#### Scenario: upstream repository error
- **GIVEN** the upstream repository refuses a push by bob
- **WHEN** the gateway relays the refusal
- **THEN** neither the response to bob nor the log contain the upstream token, and the upstream repository only saw the upstream token

#### Scenario: josh-proxy without the token
- **WHEN** one reads the environment and the incoming request headers of josh-proxy in a running instance
- **THEN** the upstream token appears in neither

### Requirement: Branch writes reserved to the gateway
As an operational prerequisite configured manually by the administrator of each served upstream GitHub repository (not provisioned automatically by the gateway or by `infra/modules/github`, which only manages GitFacet's own source repository), the upstream repository MUST carry an active branch ruleset covering all branches `refs/heads/*` (including `main`) that blocks their update, creation, deletion and forced write, requires a linear history on every branch in `refs/heads/*`, and only exempts the identity with which the gateway writes to the upstream. Any branch in `refs/heads/*` left uncovered allows direct GitHub writes that bypass push control and are served by the gateway as authoritative; without protection on `main`, the guarantees of push control do not hold. Read access to the GitHub repository MUST be restricted separately to the repository admins and to this identity: the rule does not limit reading.

#### Scenario: direct push by a repository admin
- **GIVEN** the branch rule is active on `refs/heads/*`
- **WHEN** etienne, administrator of the GitHub repository, pushes a commit on `main` with his own GitHub account, without going through the gateway
- **THEN** GitHub refuses the push and `main` is unchanged

#### Scenario: direct push to a non-default branch refused
- **GIVEN** the branch rule is active on `refs/heads/*`
- **WHEN** an actor with GitHub write access creates or updates `refs/heads/feat/direct` directly on GitHub, without going through the gateway
- **THEN** GitHub refuses the write and `refs/heads/feat/direct` is not created or modified

#### Scenario: push through the gateway
- **GIVEN** the branch rule is active on `refs/heads/*`
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md` through the gateway
- **THEN** the push is accepted, since the gateway writes with the exempted identity

#### Scenario: modification through the web interface or merge of a pull request
- **GIVEN** the branch rule is active on `refs/heads/*`
- **WHEN** an administrator of the repository modifies a file of `main` in GitHub's web interface, or merges a pull request into `main`
- **THEN** GitHub refuses the write (to be confirmed by a real test on GitHub.com, which GitHub's documentation does not settle)

### Requirement: Order of putting into service
Putting a repository into service SHALL follow this order: (1) a repository admin makes directly on GitHub the migration commit that adds `.org/` and the `.permissions`; (2) an administrator of the served upstream GitHub repository manually configures and enables the branch ruleset covering `refs/heads/*` (including `main`); (3) the gateway starts. After step 2, every branch write (`refs/heads/*`) MUST go through the gateway: no pull request merged on GitHub, no robot or continuous integration that writes directly.

#### Scenario: robot that wrote directly
- **GIVEN** a continuous integration pushed every night a generated file on `main` or a feature branch with a GitHub token
- **WHEN** it pushes after step 2
- **THEN** GitHub refuses its push; to continue, it must push through the gateway (agent accounts are outside the scope of the MVP, ADR-001)

#### Scenario: already used repository
- **GIVEN** a repository used for months, without any permission file
- **WHEN** it is put into service in this order
- **THEN** its history prior to the migration commit is invisible through the gateway (`vue-filtree` capability, requirement "Invalid permissions states in the history")

### Requirement: Emergency procedure on the upstream repository
After putting into service, a direct write on GitHub SHALL remain exceptional and follow this procedure: an administrator of the GitHub repository deliberately disables the branch rule, makes the fix directly on GitHub, then re-enables the rule. What is written in the meantime escapes all the push checks; the documentation MUST say so, with GitHub's means to notice it afterwards (version history of the rule, audit log).

#### Scenario: no real repository admin left
- **GIVEN** no repository admin can sign in any more: the root `.permissions` grants `admin` only to entries of the directory with a wrong `sub` or email, or (a repository from before ADR-019) only the ignored `admin: true` flag marks them
- **WHEN** an administrator of the GitHub repository lifts the rule, fixes `.org/` or the root `.permissions` on GitHub, then re-enables the rule
- **THEN** etienne becomes repository admin again at the next operation, and every write goes through the gateway again

#### Scenario: invalid permission file at the head
- **GIVEN** the gateway answers HTTP 503 to everyone because an invalid permission file is at the head of `main`, and therefore also refuses every push
- **WHEN** an administrator of the repository applies the procedure to fix this file
- **THEN** the gateway serves the views again from the next operation

### Requirement: Minimal log
The instance SHALL write one structured line per operation on the standard output: date, active identity provider (`oidc` or `dev`), identifier or `anonymous`, operation (`read`, `push`, `check`), result, HTTP code, duration, and for a push the upstream heads before and after and the refusal codes. It MUST NOT write any token, file content, path or commit message in it.

#### Scenario: refused push logged
- **WHEN** bob pushes `rh/direction/notes.md` and receives an `unauthorized` refusal
- **THEN** the log contains a line with `bob`, `push`, `refused`, the code `unauthorized`, and does not contain `rh/direction/notes.md`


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

### Requirement: Public probe endpoints
The host's probes do not send credentials: `/ready` and `/healthz` are therefore public and MUST only return the response code, without a version, issuer or upstream repository state. At most 16 `/ready` probes SHALL wait for a refresh at once. Beyond that, a probe MUST be answered from the last known state without waiting; when no fresh successful state exists, it gets HTTP 503 at once.

#### Scenario: probe without credentials
- **WHEN** the platform calls `/ready` or `/healthz` without credentials
- **THEN** the response carries the status code, and neither the version, nor the issuer, nor the state of the upstream repository

#### Scenario: probe flood
- **GIVEN** 16 `/ready` probes in progress
- **WHEN** another probe arrives
- **THEN** it gets the last known status at once, without waiting for a refresh
- **AND** if no fresh successful state exists, that status is HTTP 503 with an empty body. In multi-tenant mode, a tip-less success is fresh for this fallback only for `READY_TTL` (5 s).

### Requirement: Readiness answered from memory
`/ready` and `/healthz` MUST NOT count against `GITACL_MAX_CONNECTIONS` (nor queue behind it or the push lock), and `#92`'s 16-probe cap (`"Public probe endpoints"`) remains in force.
- In **fixed-repository mode**, `/ready` SHALL answer from memory (in under 1 s) using the last head check made by an action if it is younger than `GITACL_READY_CHECK_SECS` (default `10 s`) and the served-head rules are valid, and otherwise join or trigger one shared upstream head check bounded by `"Readiness refresh time limit"`. `/ready` MUST answer HTTP 503 when the last head check failed, when no successful head check is younger than `GITACL_READY_CHECK_SECS=10` and a fresh shared check fails or times out, or when the rules of the served head (or an announced newer head that fails within `GITACL_RULES_FAIL_SECS`) are invalid.
- In **multi-tenant mode** (no fixed repository, SaaS), normal `/ready` calls MUST check the control plane directly and MUST NEVER reuse a tip-less cached success (`M12`); only the saturated public-probe fallback (`> 16` concurrent probes under `"Public probe endpoints"`) MAY reuse a tip-less successful control-plane check while younger than `READY_TTL` (`5 s`).

#### Scenario: readiness while every push permit is taken (D1)
- **GIVEN** a ready fixed-repository instance whose push permits (`GITACL_MAX_CONCURRENT_PUSHES`) are occupied or blocked on an upstream write, with a successful action head check younger than `GITACL_READY_CHECK_SECS=10` (or a responsive upstream)
- **WHEN** the platform probes `/ready` every 0.5 s for 15 s
- **THEN** every probe answers HTTP 200 in less than 1 s without queuing behind pushes

#### Scenario: probe at the connection ceiling
- **GIVEN** as many Git requests are in flight as `GITACL_MAX_CONNECTIONS` allows, pushes waiting in the queue included, with a head check within `GITACL_READY_CHECK_SECS` (or a responsive upstream)
- **WHEN** the platform calls `/ready`
- **THEN** `/ready` is not blocked by the connection ceiling and answers in less than 1 s (and never more than `GITACL_HEAD_CHECK_SECS` plus local overhead if it triggers a fresh check during an upstream stall)

#### Scenario: invalid rules then fix
- **GIVEN** a commit with an invalid permission file at the head of `main`
- **WHEN** a request observes that head and `/ready` is called, then a fixing commit is pushed upstream and a fresh check or `/ready` call runs
- **THEN** the first call answers HTTP 503 and the second answers HTTP 200

#### Scenario: control plane stopped in multi-tenant mode (M12)
- **GIVEN** the SaaS image, without a fixed repository, answering `/ready` HTTP 200
- **WHEN** the control plane stops and `/ready` is called once
- **THEN** the normal call checks the control plane directly (never reusing a tip-less control-plane success) and answers HTTP 503

### Requirement: Readiness refresh time limit
In fixed-repository mode, each `/ready` upstream check SHALL join or trigger the shared head check bounded by `GITACL_HEAD_CHECK_SECS` (default `3 s`, connection and answer included): past `GITACL_HEAD_CHECK_SECS`, the check SHALL be cancelled and recorded as failed, `/ready` SHALL answer HTTP 503, and the next probe or action starts a fresh check.

#### Scenario: hung check
- **GIVEN** an upstream that accepts connections and never answers, and no action head check younger than `GITACL_READY_CHECK_SECS=10`
- **WHEN** the platform calls `/ready`
- **THEN** the shared check fails within `GITACL_HEAD_CHECK_SECS` (`3 s`), `/ready` answers HTTP 503 in under 4 s, and the next probe or action starts a new check

### Requirement: Graceful shutdown
On SIGTERM or SIGINT, the instance MUST refuse new connections at once and SHALL let the requests in flight finish for at most `GITACL_DRAIN_SECS` seconds (default 30, from 1 to 30; any other value stops the startup), then exit with code 0. In the all-in-one image, josh-proxy MUST be stopped only after the gateway has exited.

#### Scenario: read in flight during a restart (G1)
- **GIVEN** a read in progress that needs about 12 s
- **WHEN** the container receives SIGTERM 2 s after its start
- **THEN** the read succeeds, a new request 0.5 s after the signal is refused, and the container exits with code 0

#### Scenario: request that never ends
- **GIVEN** `GITACL_DRAIN_SECS=30` and a request in flight that does not end
- **WHEN** the instance receives SIGTERM
- **THEN** the gateway exits with code 0 about 30 s later, then josh-proxy is stopped

### Requirement: Host stop delay
The deployment MUST give the instance at least `GITACL_DRAIN_SECS` plus a few seconds between the stop signal and a forced kill. The provided Railway templates (`dist/railway/railway.toml` and `dist/saas/railway.toml`) SHALL set `drainingSeconds = 40` and the provided Compose file `stop_grace_period: 40s`. OpenTofu-managed Railway deployments (`infra/modules/railway`) MUST enforce an equivalent drain delay (configuring it in `infra/modules/railway/main.tf` is tracked as an infra follow-up because the Railway Terraform provider resource currently omits `drainingSeconds`).

#### Scenario: Railway template
- **WHEN** an instance is deployed from `dist/railway/railway.toml` or `dist/saas/railway.toml` with the default drain
- **THEN** Railway waits 40 s after SIGTERM before killing it, more than the 30 s drain

### Requirement: Discovery address with oidc
With `oidc` only, the gateway SHALL also serve `GET /.well-known/oauth-protected-resource` (discovery for the CLI, `identite` capability). No web sign-in page is served: sign-in goes through the `gfct` CLI. Service accounts do not use the MCP connector in V1; autonomous agents clone, fetch and push through Git and `gfct`.

#### Scenario: discovery with oidc
- **GIVEN** the `oidc` provider is active
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the response is HTTP 200

### Requirement: Git LFS is unsupported in V1
The image MUST return HTTP 404 for Git LFS endpoints. It MUST treat an LFS pointer committed through ordinary Git as a normal file and MUST enforce GitHub's 100 MiB file limit without implementing an object-storage service.

#### Scenario: LFS request
- **WHEN** a client requests `/<repository>.git/info/lfs/objects/batch`
- **THEN** the image returns HTTP 404 and does not contact an LFS object store

### Requirement: V1 operational roadmap and pre-production gates
The V1 roadmap SHALL include Josh view-diff CI, a minimal deployable image and targeted security audits. GitHub Free CI is advisory and non-blocking for now. Before production activation, pre-production SHALL exercise GitHub App installation, callback proof validation and long-lived token renewal or revocation. The weekly-cap reviewer key may be documented with its owner and rotation procedure, but no secret value SHALL be rotated, printed or exposed in this repository.

#### Scenario: pre-production GitHub App plan
- **GIVEN** the staging GitHub App and its callback are configured
- **WHEN** the pre-production plan runs installation, callback, token renewal and revocation tests
- **THEN** it records the live callback payload and proves that a revoked or suspended installation cannot serve the repository before production activation

### Requirement: Readiness conditions
The conditions of `/ready` SHALL be: josh-proxy answers locally with the three hardened settings; with `oidc`, the issuer's discovery and keys are loaded; the reference repository is filled and the served head has its rules loaded; the upstream repository answers with the upstream token and contains `main`, per requirements `"Readiness answered from memory"` and `"Readiness refresh time limit"`.

#### Scenario: main missing upstream
- **GIVEN** the upstream repository answers with the upstream token but no longer contains `main`
- **WHEN** the platform calls `/ready` after any prior successful action head check is older than `GITACL_READY_CHECK_SECS=10` (or after an action head check observes `main` missing)
- **THEN** the response is HTTP 503 with an empty body

#### Scenario: josh-proxy not hardened
- **GIVEN** josh-proxy answers locally without one of its three hardened settings
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body

### Requirement: Operator status
`GET /status` SHALL list only the repositories of which the authenticated caller is a repository admin, each with its threshold states (`reference-repository`) and its own counters (requests in flight, pushes queued, checks per second, alerts). It MUST contain no path, file name, identity, key or whole-instance figure (those stay in the operator's log and alerts). A caller who is repository admin of none MUST get the same HTTP 404 as an unknown address.

#### Scenario: status refused to a non-repository-admin
- **WHEN** bob, who is not a repository admin, or a caller without credentials, calls `GET /status`
- **THEN** the response is HTTP 404, identical to `GET /admin`

#### Scenario: status for a repository admin
- **GIVEN** a repository of 2.5 GiB above an envelope limit of 2 GiB
- **WHEN** antoine, repository admin, calls `GET /status`
- **THEN** the response gives that repository's guarantee threshold as exceeded with 2.5 GiB and 2 GiB and its counters, and contains no path, file name, identity or key

#### Scenario: two workspaces on one hosted instance
- **GIVEN** workspaces A and B on one instance, B's repository outside the envelope, and zoe repository admin of A only
- **WHEN** zoe calls `GET /status`
- **THEN** the response lists only A's repository and A's counters, nothing in it reveals that B exists, and a caller with no workspace gets the 404 of an unknown address
