## MODIFIED Requirements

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

### Requirement: Readiness check endpoint
`GET /ready` SHALL answer HTTP 200 only if every condition of `"Readiness conditions"` holds; otherwise HTTP 503. The host's probes do not send credentials: `/ready` and `/healthz` are therefore public and MUST only return the response code, without a version, issuer or upstream repository state. The details go into the log, without secrets. Preserving `#92` (`fix-graceful-shutdown-and-push-admission`), as modified in `"Readiness answered from memory"`, `"Readiness refresh time limit"`, and `"Readiness head check"`:
- **Fixed-repository mode**: for the upstream condition, `/ready` reuses the last action head check if younger than `GITACL_READY_CHECK_SECS=10` (and served-head rules are valid), otherwise joins or triggers one shared head check bounded by `GITACL_HEAD_CHECK_SECS=3` (per `"Readiness answered from memory"` and `"Readiness refresh time limit"`).
- **Multi-tenant mode (no fixed repository, SaaS)**: normal `/ready` calls MUST check the control plane directly and MUST NEVER reuse a tip-less control-plane success (`M12`); only the saturated public-probe fallback (beyond `#92`'s 16 concurrent `/ready` probes) MAY reuse a tip-less successful control-plane check while younger than `READY_TTL` (`5 s`).
- **Probe flood cap (`"Public probe endpoints"`, `#92`)**: at most 16 `/ready` probes SHALL wait for a refresh/check at once; excess probes answer immediately from the last fresh known state, or HTTP 503 if none exists.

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

#### Scenario: control plane stopped (multi-tenant, M12)
- **GIVEN** the SaaS image, without a fixed repository, answering `/ready` HTTP 200
- **WHEN** the control plane stops and `/ready` is called once
- **THEN** the normal call checks the control plane directly (never reusing a tip-less control-plane success) and answers HTTP 503

### Requirement: Readiness answered from memory
With a fixed repository, `/ready` SHALL answer from memory (in under 1 s) using the last head check made by an action if it is younger than `GITACL_READY_CHECK_SECS` (default `10 s`) and the served-head rules are valid, and otherwise join or trigger one shared upstream head check bounded by `GITACL_HEAD_CHECK_SECS` (`3 s`), never queued behind `GITACL_MAX_CONNECTIONS` or the push lock (replacing `#92`'s 60 s tip-reuse window and 5 s background-refresh trigger). `/ready` MUST answer HTTP 503 when the last head check failed, when no successful head check is younger than `GITACL_READY_CHECK_SECS=10` and a fresh shared check fails or times out, or when the rules of the served head (or an announced newer head that fails within `GITACL_RULES_FAIL_SECS`) are invalid. Without a fixed repository (multi-tenant SaaS), normal `/ready` calls MUST check the control plane directly and MUST NEVER reuse a tip-less cached success (`M12`); only the saturated public-probe fallback (beyond `#92`'s 16 concurrent probes under `"Public probe endpoints"`) MAY reuse a tip-less successful control-plane check while younger than `READY_TTL` (`5 s`).

#### Scenario: readiness while every push permit is taken (D1)
- **GIVEN** a ready fixed-repository instance whose push permits (`GITACL_MAX_CONCURRENT_PUSHES`) are occupied or blocked on an upstream write, with a successful action head check younger than `GITACL_READY_CHECK_SECS=10` (or a responsive upstream)
- **WHEN** the platform probes `/ready` every 0.5 s for 15 s
- **THEN** every probe answers HTTP 200 in less than 1 s without queuing behind pushes

#### Scenario: invalid rules then fix
- **GIVEN** a commit with an invalid permission file at the head of `main`
- **WHEN** a request observes that head and `/ready` is called, then a fixing commit is pushed upstream and a fresh check or `/ready` call runs
- **THEN** the first call answers HTTP 503 and the second answers HTTP 200

#### Scenario: control plane stopped in multi-tenant mode (M12)
- **GIVEN** the SaaS image, without a fixed repository, answering `/ready` HTTP 200
- **WHEN** the control plane stops and `/ready` is called once
- **THEN** the normal call checks the control plane directly (never reusing a tip-less control-plane success) and answers HTTP 503

### Requirement: Readiness refresh time limit
In fixed-repository mode, each `/ready` upstream check SHALL join or trigger the shared head check bounded by `GITACL_HEAD_CHECK_SECS` (default `3 s`, connection and answer included, replacing `#92`'s 30 s background refresh timeout and 60 s stale-tip reuse): past `GITACL_HEAD_CHECK_SECS`, the check SHALL be cancelled and recorded as failed, `/ready` SHALL answer HTTP 503 (never returning HTTP 200 from a stale check older than `GITACL_READY_CHECK_SECS=10`), and the next probe or action starts a fresh check.

#### Scenario: hung check
- **GIVEN** an upstream that accepts connections and never answers, and no action head check younger than `GITACL_READY_CHECK_SECS=10`
- **WHEN** the platform calls `/ready`
- **THEN** the shared check fails within `GITACL_HEAD_CHECK_SECS` (`3 s`), `/ready` answers HTTP 503 in under 4 s, and the next probe or action starts a new check

### Requirement: Confined upstream token
The upstream token MUST only be used between the gateway and the upstream repository: never returned to a client, never written in the log, an error message or a `/ready` response, and never given to josh-proxy, whose upstream is the gateway's internal service (`reference-repository` capability). The credentials sent by a client MUST NOT be forwarded to the upstream repository.

#### Scenario: upstream repository error
- **GIVEN** the upstream repository refuses a push by bob
- **WHEN** the gateway relays the refusal
- **THEN** neither the response to bob nor the log contain the upstream token, and the upstream repository only saw the upstream token

#### Scenario: josh-proxy without the token
- **WHEN** one reads the environment and the incoming request headers of josh-proxy in a running instance
- **THEN** the upstream token appears in neither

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

## ADDED Requirements

### Requirement: Discovery address with oidc
With `oidc` only, the gateway SHALL also serve `GET /.well-known/oauth-protected-resource` (discovery for the CLI, `identite` capability). No web sign-in page is served: sign-in goes through the `gfct` CLI.

#### Scenario: discovery with oidc
- **GIVEN** the `oidc` provider is active
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the response is HTTP 200

### Requirement: Readiness conditions
The conditions of `/ready` SHALL be: josh-proxy answers locally with the three hardened settings; with `oidc`, the issuer's discovery and keys are loaded; the reference repository is filled and the served head has its rules loaded; the upstream repository answers with the upstream token and contains `main`, per requirement "Readiness head check".

#### Scenario: main missing upstream
- **GIVEN** the upstream repository answers with the upstream token but no longer contains `main`
- **WHEN** the platform calls `/ready` after any prior successful action head check is older than `GITACL_READY_CHECK_SECS=10` (or after an action head check observes `main` missing)
- **THEN** the response is HTTP 503 with an empty body

#### Scenario: josh-proxy not hardened
- **GIVEN** josh-proxy answers locally without one of its three hardened settings
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body

### Requirement: Readiness head check
In **fixed-repository mode** (aligned with the modified `"Readiness answered from memory"` and `"Readiness refresh time limit"` requirements), `/ready` SHALL answer from memory (in under 1 s) using the last head check made by an action if it is less than 10 seconds old (`GITACL_READY_CHECK_SECS=10`), and otherwise join or trigger one head check shared with actions and bounded by `GITACL_HEAD_CHECK_SECS` (`3 s`), never queued behind `GITACL_MAX_CONNECTIONS` or the push lock. In **multi-tenant mode** (no fixed repository), normal `/ready` calls retain `#92`'s per-probe control-plane check (never backed by a tip-less cached success, with `READY_TTL=5 s` fallback allowed only when `> 16` concurrent `/ready` probes saturate `"Public probe endpoints"`). `/ready` and `/healthz` MUST NOT count against `GITACL_MAX_CONNECTIONS`, and `#92`'s 16-probe cap remains in force.

#### Scenario: probe at the connection ceiling
- **GIVEN** as many Git requests are in flight as `GITACL_MAX_CONNECTIONS` allows, pushes waiting in the queue included, with a head check within `GITACL_READY_CHECK_SECS` (or a responsive upstream)
- **WHEN** the platform calls `/ready`
- **THEN** `/ready` is not blocked by the connection ceiling and answers in less than 1 s (and never more than `GITACL_HEAD_CHECK_SECS` plus local overhead if it triggers a fresh check during an upstream stall)

### Requirement: Operator status
`GET /status` SHALL list only the repositories of which the authenticated caller is a super-admin, each with its threshold states (`reference-repository`) and its own counters (requests in flight, pushes queued, checks per second, alerts). It MUST contain no path, file name, identity, key or whole-instance figure (those stay in the operator's log and alerts). A caller who is super-admin of none MUST get the same HTTP 404 as an unknown address.

#### Scenario: status refused to a non super-admin
- **WHEN** bob, who is not a super-admin, or a caller without credentials, calls `GET /status`
- **THEN** the response is HTTP 404, identical to `GET /admin`

#### Scenario: status for a super-admin
- **GIVEN** a repository of 2.5 GiB above an envelope limit of 2 GiB
- **WHEN** antoine, super-admin, calls `GET /status`
- **THEN** the response gives that repository's guarantee threshold as exceeded with 2.5 GiB and 2 GiB and its counters, and contains no path, file name, identity or key

#### Scenario: two workspaces on one hosted instance
- **GIVEN** workspaces A and B on one instance, B's repository outside the envelope, and zoe super-admin of A only
- **WHEN** zoe calls `GET /status`
- **THEN** the response lists only A's repository and A's counters, nothing in it reveals that B exists, and a caller with no workspace gets the 404 of an unknown address
