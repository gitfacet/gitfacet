# Wave 2: three disjoint work packages

**Status:** ready to distribute, December 9, 2026. Technical reference: [`saas-multitenant-blueprint.md`](saas-multitenant-blueprint.md), called "the plan" below. Each package is entrusted to an `Opus 5.5 Medium` worker.

| Package | Name | Purpose | Issues |
|---|---|---|---|
| A | `Opus-Core` | Modular core of the single-tenant image, pack maintenance, upstream refusal, scenario catalog | #22, #16, #23, #17 |
| B | `Opus-Pool` | josh pool, SaaS tenant resolution, SaaS binary and image, multi-tenant suite | #15 |
| C | `Opus-Web` | `web/` application: Postgres, GitHub App, tokens, interface, production image | — |

## 1. Common rules

1. **A file has only one owner.** Each package only creates, modifies and deletes the files of its list (§3, §4, §5). The list reads by paths: any file under a listed folder belongs to the package.
2. **Need for a file of another package:** the worker stops on that point, describes it in their report (file, desired change, reason) and continues the rest. They do not modify it.
3. **Files frozen for everyone:** `docs/design/**`, `cli/**`, `site/**`, `dist/release/**` (produced by the release chain), `openspec/specs/**` (updated at archiving, see §5 of the plan).
4. **The plan is authoritative.** Package names, signatures, environment variables, JSON format and messages cited in the plan are taken over as they are. A deviation deemed necessary is reported in the report with its reason, not decided silently.
5. **No secret** in the code, the tests, the logs or the commit messages.
6. **End-of-package report:** the output of the acceptance commands, the list of modified files (`git diff --name-only`), the deviations from the plan, the points to check of §6 of the plan that concern the package.

## 2. Order, branches and interfaces

### 2.1 Work order

```text
A1 ──▶ A2 ──▶ A3 ──▶ A4 ──▶ A5          package A (milestones of §2.10 of the plan)
 │      │
 │      └──▶ B2 (binary, image, suite)   package B
 └──▶ B1 (the two modules)

C: independent of A and B, starts right away
```

| Package | Starting branch | Merge |
|---|---|---|
| A | `main` | first |
| B | commit A1 of package A; rebased on A2, then on the end of A | after A |
| C | `main` | at any time |

Packages A and B touch no common file: the rebases of B are conflict-free.

### 2.2 Handover A → B at milestone A1

Only dated exception to the ownership rule. In commit A1, package A creates three skeletons, then never touches them again:

| Skeleton | Content created by A |
|---|---|
| `server/modules/josh-pool/` | `Cargo.toml` (package `gitacl-josh-pool`) and empty `src/lib.rs` |
| `server/modules/tenant-saas/` | `Cargo.toml` (package `gitacl-tenant-saas`) and empty `src/lib.rs` |
| `server/crates/saas/` | `Cargo.toml` (package `gitfacet-saas`, §2.1 of the plan) and `src/main.rs` reduced to `fn main() {}` |

External dependencies that A writes into these three `Cargo.toml`, so that `server/Cargo.lock` is complete from A1:

| Package | Dependencies | Test dependencies |
|---|---|---|
| `gitacl-josh-pool` | `gitacl-core`, `anyhow`, `tokio` (macros, rt-multi-thread, process, sync, time, fs, net, signal), `tracing`, `libc` | `tokio` |
| `gitacl-tenant-saas` | `gitacl-core`, `anyhow`, `reqwest` (same options as `git-acl-gateway`), `serde`, `serde_json`, `base64`, `tokio` (macros, rt, sync, time), `tracing` | `axum`, `tokio` |
| `gitfacet-saas` | list of §2.1 of the plan, plus `anyhow`, `reqwest`, `tokio`, `tracing`, `tracing-subscriber` | — |

After A1, these three folders belong to package B, `Cargo.toml` included. **`server/Cargo.lock` stays with package A**: package B adds no external dependency absent from this file. If it needs one, it asks for it (rule 2 of §1).

### 2.3 Interfaces between packages

| No. | Interface | Provided by | Used by | Definition |
|---|---|---|---|---|
| I1 | Rust types and interfaces of `gitacl-core`, including `PackMaintenance` | A (milestone A1) | B | plan §2.2 and §2.7 |
| I2 | `gitacl_gateway` library: `Gateway`, `GatewayConfig`, `serve` | A (milestone A2) | B | plan §2.2 |
| I3 | Constructors `Oidc::from_env`, `Dev::new`, `JoshPolicy::new` | A (milestone A3) | B | plan §2.2 |
| I4 | `POST /api/internal/repo-token` and `GET /api/health` | C | B | plan §4.5 and below |
| I5 | Content of the Clerk identity token | existing Clerk setting | A (`identity-oidc`), C (`user_…` identifier) | plan §2.5 |
| I6 | Entry points called by continuous integration | B and C | A (`ci.yml`) | §2.4 |
| I7 | Environment variables | each package for its own | all | §2.5 |

**I4, reminder of the exact format.** Request:

```json
{"user_id": "user_2abcDEF", "repo": "acme/company-brain", "refresh": false}
```

with the headers `Authorization: Bearer <INTERNAL_API_SECRET>` and `Content-Type: application/json`.

Responses:

| Code | Body |
|---|---|
| 200 | `{"workspace_id":"<uuid>","workspace_slug":"acme","repo":"acme/company-brain","branch":"main","token":"ghs_…","expires_at":"2026-12-09T15:04:05Z"}` |
| 400 | `{"error":"invalid_request","detail":"…"}` |
| 401 | `{"error":"unauthorized"}` |
| 403 | `{"error":"forbidden"}` |
| 503 | `{"error":"unavailable"}` |

`GET /api/health`: 200 `{"ok":true}` or 503. Package B tests against a fake control plane that respects this format; package C tests that its responses have exactly these fields.

**I5, expected content of the identity token:** `iss` = `OIDC_ISSUER`, `aud` = client identifier of `gfct`, `sub` = `user_…`, `email`, `email_verified`, `exp`, `iat`. RS256 signature.

### 2.4 Entry points for continuous integration (I6)

Package A adds three jobs to `.github/workflows/ci.yml`. The last two are skipped as long as the script does not exist (step condition `hashFiles(...) != ''`).

| Job | Command | Script provided by |
|---|---|---|
| `e2e-endurance` | `bash tests/e2e/run-endurance.sh` | A |
| `e2e-multitenant` | `bash tests/e2e/run-multitenant-e2e.sh` | B |
| `web` | `bash web/scripts/ci.sh` | C |

### 2.5 Environment variables (I7)

| Variable | Read by | Package | Reference |
|---|---|---|---|
| `GITACL_LISTEN`, `PORT`, `GITACL_STATE_DIR`, `PUBLIC_URL`, `GITACL_MAX_FILE_BYTES`, `GITACL_MAX_PUSH_BYTES` | `gitacl_gateway` library | A | plan §2.2 |
| `GITACL_REPO`, `GITHUB_REPO`, `GITACL_BRANCH` | `tenant-single` | A | plan §2.6 |
| `UPSTREAM_BACKEND`, `GITACL_UPSTREAM_TOKEN`, `GITHUB_TOKEN`, `GITACL_UPSTREAM_USER` | `upstream-*` | A | plan §2.6 |
| `IDENTITY_PROVIDER`, `OIDC_ISSUER`, `OIDC_AUDIENCES`, `OIDC_ORG_ID`, `OIDC_CLI_CLIENT_ID`, `OIDC_CLI_CLIENT_SECRET`, `OIDC_MAX_LIFETIME_SECS`, `ORG_DOMAIN`, `OIDC_USER_CLAIM` | `identity-*` | A | plan §2.5 |
| `GITACL_JOSH_URL`, `GITACL_JOSH_DIR` | `StaticJosh` | A | plan §2.6 |
| `GITACL_REPACK_SOFT_PACKS`, `GITACL_REPACK_HARD_PACKS`, `GITACL_REPACK_TIMEOUT_SECS`, `GITACL_GIT_BIN` | `PackMaintenance` | A | plan §2.7 |
| `JOSH_POOL_*`, `JOSH_PROXY_BIN`, `JOSH_REMOTE` | `JoshPool` | B | plan §3.2 |
| `GITFACET_CONTROL_URL`, `GITFACET_CONTROL_ALLOW_HTTP`, `GITFACET_CONTROL_TIMEOUT_MS`, `GITFACET_MEMBERSHIP_TTL_SECS`, `GITFACET_TOKEN_TTL_SECS` | `tenant-saas` | B | plan §3.1 |
| `INTERNAL_API_SECRET` | `tenant-saas` and `web` | B and C | plan §3.1, §4.5 |
| all the variables of §4.8 of the plan | `web` | C | plan §4.8 |

---

## 3. Package A — `Opus-Core`

### 3.1 Objective

Split the single-tenant gateway into core and modules (#22) without changing its behavior, except three intended changes: new order of the HTTP chain (plan §2.4), automatic pack maintenance (#16), upstream refusal messages (#23). Fix the scenario catalog (#17).

### 3.2 Owned files

| Path | Remark |
|---|---|
| `server/Cargo.toml`, `server/Cargo.lock`, `server/README.md` | |
| `server/crates/acl/**` | including the new fixture `tests/fixtures/company-repo/` |
| `server/crates/core/**` | new |
| `server/crates/gateway/**` | |
| `server/modules/identity-dev/**`, `identity-oidc/**`, `tenant-single/**`, `upstream-github/**`, `upstream-local-git/**`, `policy-josh/**` | new |
| `dist/Dockerfile`, `dist/entrypoint.sh`, `dist/assemble.sh`, `dist/docker-compose.yml`, `dist/railway/**`, and any other existing file directly under `dist/` | except `dist/Dockerfile.saas`, `dist/saas/**` (package B) and `dist/release/**` (frozen) |
| `tests/**` | except `tests/e2e/run-multitenant-e2e.sh`, `tests/e2e/run-saas-live-smoke.sh`, `tests/e2e/multitenant/**` (package B) |
| `.github/workflows/**`, `.dockerignore` | |
| `examples/**`, `README.md` (root) | `examples/company-repo/` is moved |
| `docs/**` | except `docs/design/**` (frozen) |
| `openspec/changes/passe2-coeur-modulaire/**` | new |

Dated exception: the three skeletons of §2.2, created in commit A1 then handed over to package B.

### 3.3 Work

Follow milestones A1 to A5 of §2.10 of the plan. Detail per issue:

**#22 — split**

1. Create `gitacl-core`: types, interfaces, `AclStore`, `Bounded`, `RepoPath`, `PackMaintenance` (plan §2.2, §2.3, §2.7).
2. Turn `gateway` into a generic library plus an assembly binary; apply the order path → identity → tenant → josh → permissions and the table of responses (plan §2.4).
3. Create the six modules and their constructors (plan §2.2, §2.6). Add `sub` and `OIDC_USER_CLAIM` (plan §2.5).
4. Declare the Cargo features (plan §2.1).
5. Adapt `dist/Dockerfile`, `dist/assemble.sh` (also copy `server/modules`), `tests/e2e/passerelle.Dockerfile`, the suites (`UPSTREAM_BACKEND=local-git`).
6. Move `examples/company-repo/` to `server/crates/acl/tests/fixtures/company-repo/` and update `server/crates/acl/tests/compile.rs`, `README.md` and the documents that cite it, in the same commit.
7. Update `docs/architecture-modules.md`, write `docs/adr/ADR-007-pipeline-multi-locataire.md`, update `server/README.md` (variables, maintenance, messages).

**#16 — pack maintenance**: plan §2.7. `StaticJosh` calls `PackMaintenance` when `GITACL_JOSH_DIR` is defined; `dist/entrypoint.sh` exports it in all-in-one mode; write `tests/e2e/run-endurance.sh`.

**#23 — upstream refusal**: plan §2.8. Classification in `acl::push_policy`, wiring in `push.rs`, log per cause, addition to R5 of the absence of `pull --rebase`.

**#17 — catalog**: plan §2.9.

**Specification deviations**: write in `openspec/changes/passe2-coeur-modulaire/` the three deviations of package A (plan §5).

### 3.4 Out of scope

- No code in `server/modules/josh-pool`, `server/modules/tenant-saas`, `server/crates/saas` beyond the skeletons.
- No change in `web/` or `cli/`.
- The OSS image keeps its josh launched by `entrypoint.sh` (decision D9 of the plan).

### 3.5 Acceptance criteria

Each line is a command and its expected result, run from the root of the repository.

| No. | Command | Expected |
|---|---|---|
| A-1 | `(cd server && cargo fmt --check)` | code 0 |
| A-2 | `(cd server && cargo clippy --all-targets --locked -- -D warnings)` | code 0 |
| A-3 | `(cd server && cargo test --locked)` | code 0, no ignored test added |
| A-4 | `(cd server && cargo build --locked -p git-acl-gateway --no-default-features --features tenant-single,policy-josh,identity-oidc,upstream-github)` | code 0 |
| A-5 | `(cd server && cargo tree --locked -p gitacl-core -e normal \| grep -cE 'gitacl-(identity\|tenant\|upstream\|policy\|josh)\|axum\|jsonwebtoken')` | `0` |
| A-6 | `(cd server && cargo tree --locked -p git-acl-gateway -e normal \| grep -cE 'gitacl-(tenant-saas\|josh-pool)')` | `0` |
| A-7 | `bash tests/e2e/run-core.sh` | code 0, all scenarios successful, none removed or disabled compared with `main` |
| A-8 | `bash tests/e2e/run-oidc-e2e.sh` | code 0, R1 to R5 successful |
| A-9 | `bash tests/e2e/run-endurance.sh` | code 0: 45 pushes and 45 clones successful, never more than 28 packs, at least one repack line in the log, no occurrence of `slotmap` |
| A-10 | `./dist/assemble.sh /tmp/gitacl-dist && docker build -t git-acl-dist:ci /tmp/gitacl-dist && VERIFY_DOCKER_IMAGE=git-acl-dist:ci bash tests/ci/verify-dist-and-workflows.sh` | code 0 |
| A-11 | `grep -c 'à la racine\*\*' tests/e2e/SCENARIOS.md` then `grep -c 'sans .@all. à la racine' tests/e2e/SCENARIOS.md tests/e2e/core/lib.sh` | `0` everywhere |
| A-12 | `test ! -e examples/company-repo && test -d server/crates/acl/tests/fixtures/company-repo` | code 0 |
| A-13 | `grep -rn 'réessayez après git pull --rebase' server tests` | no line |

**Required unit tests** (checked by A-3):

| Subject | Cases |
|---|---|
| `RepoPath::parse` | each forbidden item of §2.3 of the plan refused (`@`, `:`, `~`, `%`, `..`, `//`, empty segment, segment ending in `.git`, more than 4 segments, more than 255 bytes); valid cases accepted |
| HTTP chain | without credentials on a well-formed path: 401 whatever the repository; with credentials on an unknown repository: 404; the two 401s (no token, refused token) are identical; `resolve` is never called before a valid identity |
| `identity-oidc` | `external_subject` = `sub`; empty `sub` refused; `OIDC_USER_CLAIM` absent, `email`, `preferred_username`; non-conforming value refused |
| `AclStore` | two tenants at the same commit have two distinct cache entries |
| `PackMaintenance` | built command contains `--cruft` and not `-a`; a push in progress delays the repack; a repack in progress delays a push; a read is not delayed below the hard threshold; at the hard threshold a read waits; two workspaces do not block each other; failure of `git` → lock released |
| `classify_upstream_failure` | at least one entry per line of the table of §2.8 of the plan, including the output of scenario R5 → `Denied` and `head_moved` taking priority |
| Upstream refusal | the line sent to the client always starts with `git-acl: refusé : refs/heads/main : amont : ` ("refused: … upstream:"); no output of `git` appears in it |

---

## 4. Package B — `Opus-Pool`

### 4.1 Objective

Deliver the multi-tenant SaaS image: `ClerkSaasResolver`, `JoshPool`, the `gitfacet-saas` binary, its image, and a hermetic suite that proves isolation between two organizations.

### 4.2 Owned files

| Path | Remark |
|---|---|
| `server/modules/josh-pool/**` | starting from the A1 skeleton |
| `server/modules/tenant-saas/**` | starting from the A1 skeleton |
| `server/crates/saas/**` | starting from the A1 skeleton |
| `dist/Dockerfile.saas` | new |
| `dist/saas/**` | new: `entrypoint.sh`, `railway.toml`, `README.md`, example of variables |
| `tests/e2e/run-multitenant-e2e.sh` | new |
| `tests/e2e/run-saas-live-smoke.sh` | new |
| `tests/e2e/multitenant/**` | new: Compose file, upstream with two repositories, fake control plane |
| `openspec/changes/saas-josh-pool/**` | new |

Package B **reads** the files of the existing suite without modifying them (`tests/e2e/versions.env`, `tests/e2e/oidc/mock-idp.py`, base images of `dist/Dockerfile`).

### 4.3 Work

| Milestone | Content | Depends on |
|---|---|---|
| B1 | `gitacl-tenant-saas` (plan §3.1) and `gitacl-josh-pool` (plan §3.2), with their unit tests. The pool is tested with a fake `josh-proxy` designated by `JOSH_PROXY_BIN` and a fake disk | A1 |
| B2 | `server/crates/saas/src/main.rs` (plan §3.4), `dist/Dockerfile.saas`, `dist/saas/entrypoint.sh` | A2, A3 |
| B3 | Hermetic suite `tests/e2e/run-multitenant-e2e.sh` and live check script | B2 |
| B4 | Specification deviations of package B (plan §5), `dist/saas/README.md` (variables, Railway topology of §3.6 of the plan) | B3 |

**Hermetic suite.** Everything runs in Docker, without Internet:

- a local upstream with two repositories, `gitfacet/e2e-tenant-a` and `gitfacet/e2e-tenant-b`, each protected by its own credentials (A's token does not read B);
- a fake control plane that respects interface I4, whose state (members, repositories, tokens) is modified during the test, and that logs each call;
- the SaaS image built with `--build-arg CARGO_FEATURES=identity-dev`, `IDENTITY_PROVIDER=dev`, `JOSH_REMOTE` pointed at the local upstream;
- two people: `alice` (organization A) and `bob` (organization B).

Mandatory scenarios:

| No. | Scenario | Expected |
|---|---|---|
| M01 | `alice` clones repository A; `bob` clones repository B | two successes, correct contents |
| M02 | `alice` requests repository B, then a repository that does not exist | 404 in both cases; identical code, headers and body |
| M03 | Without credentials: repository A, then nonexistent repository | identical 401s; no call received by the control plane |
| M04 | Trap paths (`@`, `:`, `~`, `%2e%2e`, `..`, three segments) with `alice`'s credentials | 404; no call to the control plane; no josh process started |
| M05 | `bob` requests on repository B the head commit of repository A | refused; no object of A is served |
| M06 | After M01 | the upstream log shows that each repository was read only with its own credentials |
| M07 | `JOSH_POOL_IDLE_SECS=3`: wait 6 s, then re-clone A | zero `josh-proxy` processes after the wait; A's folder still exists; the second clone succeeds |
| M08 | `JOSH_POOL_MAX_WORKERS=1`: operations A, B, A in sequence | three successes; never more than one `josh-proxy` process |
| M09 | `JOSH_POOL_MAX_WORKERS=2`, `GITACL_REPACK_SOFT_PACKS=6`: fill A up to the threshold while `bob` clones B in a loop | repack logged for A only; the number of packs of A goes down; no operation of B fails or waits; the pack files of B are not touched |
| M10 | Remove `alice` from organization A in the control plane (`GITFACET_MEMBERSHIP_TTL_SECS=2`) | 404 for `alice` within 3 s at most |
| M11 | Change the upstream credentials of repository A, then provide the new ones to the control plane | first operation: 502; the control plane then receives a request with `"refresh": true`; the next operation succeeds |
| M12 | Stop the control plane | `/ready` returns 503; a request for a repository not yet in cache returns 503, neither 401 nor 404 |

**Live check** (`tests/e2e/run-saas-live-smoke.sh`), on preproduction and the private repositories `gitfacet/e2e-tenant-a` and `gitfacet/e2e-tenant-b`: repeats M01, M02, M03 with real identity tokens. Variables: `GITFACET_LIVE_URL`, `GITFACET_LIVE_TOKEN_A`, `GITFACET_LIVE_TOKEN_B`. Without these variables, the script displays `SKIP` and exits with code 0.

### 4.4 Out of scope

- No change in `gitacl-core`, `gateway`, the OSS modules, `server/Cargo.toml`, `server/Cargo.lock`.
- No change in `web/`.
- No continuous deployment files (issue #13).
- No switch of the OSS image to the pool (plan §3.7).

### 4.5 Acceptance criteria

| No. | Command | Expected |
|---|---|---|
| B-1 | `(cd server && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings)` | code 0 |
| B-2 | `(cd server && cargo test --locked -p gitacl-josh-pool -p gitacl-tenant-saas -p gitfacet-saas)` | code 0 |
| B-3 | `git diff --exit-code <package A branch> -- server/Cargo.lock server/Cargo.toml` | code 0 (no difference) |
| B-4 | `(cd server && cargo tree --locked -p gitfacet-saas -e normal \| grep -cE 'gitacl-(identity-dev\|tenant-single\|upstream-)')` | `0` |
| B-5 | `docker build -f dist/Dockerfile.saas -t gitfacet-saas:test .` | code 0 |
| B-6 | `docker run --rm -e IDENTITY_PROVIDER=dev gitfacet-saas:test` | non-zero code; the output contains `module absent de cette image : identity-dev` ("module absent from this image") |
| B-7 | `docker run --rm gitfacet-saas:test` (without variables) | non-zero code; the output names the first missing mandatory variable; no secret displayed |
| B-8 | `bash tests/e2e/run-multitenant-e2e.sh` | code 0; M01 to M12 successful |
| B-9 | `bash tests/e2e/run-saas-live-smoke.sh` (without variables) | code 0; the output contains `SKIP` |
| B-10 | `grep -rnE 'ghs_\|Bearer [A-Za-z0-9]' <gateway log produced by B-8>` | no line |

**Required unit tests** (checked by B-2):

| Subject | Cases |
|---|---|
| `ClerkSaasResolver` | each line of the table "responses of `web`" of §3.1 of the plan; non-conforming repository or subject → `Unknown` without network call; second call within the lifetime → no network call; expired membership → new call; `upstream_denied` → the next call carries `"refresh": true`; two simultaneous calls → a single network call; token never more than 45 min in cache; the debug representation does not contain the token; `http` address refused outside the permitted cases |
| `JoshPool` | startup at the first lease only; two simultaneous leases → a single startup; beyond `JOSH_POOL_MAX_WORKERS`, the oldest idle one is stopped; all busy → `Busy` after the delay; stop on inactivity; no stop of a process that has a lease; folder kept after stop; disk cleanup from the oldest to the most recent down to the low threshold, with a fake disk; a folder in use is never deleted; critical threshold → refusal of a new workspace; non-conforming workspace identifier refused; environment of the launched process: three hardening settings present, no secret variable |

---

## 5. Package C — `Opus-Web`

### 5.1 Objective

Make `web/` the control plane of the SaaS: Railway Postgres database, installation of the `GitFacet` GitHub App, installation tokens limited to one repository, repository management interface per Clerk organization, production image.

### 5.2 Owned files

| Path | Remark |
|---|---|
| `web/**` | the whole folder, including `web/Dockerfile`, `web/.dockerignore`, `web/railway.toml`, `web/scripts/**`, `web/db/**` |
| `openspec/changes/saas-web-github-app/**` | new |

To delete within this scope: `web/vercel.json`, `web/app/git-token/`, the `@neondatabase/serverless` dependency.

### 5.3 Work

| Milestone | Content | Plan |
|---|---|---|
| C1 | `pg`, `lib/server/db.ts`, `db/migrate.mjs`, `db/migrations/0002_github_installations.sql`, scripts `npm test` and `npm run migrate`, `web/scripts/ci.sh` | §4.1, §4.2, §4.9 |
| C2 | real `lib/server/github-token.ts` (application token, installation token, cache); new version of `lib/repo-token.ts` and of the internal route; `/api/health` | §4.4, §4.5 |
| C3 | Installation: `/api/github/install`, `/api/github/callback`, `/api/github/claim`, `syncInstallation`, `/api/github/webhook`; exclusions of `proxy.ts` | §4.3 |
| C4 | Organization routes and interface: dashboard, repository page, `/connect/choose`, removal of `/git-token`, parameterized permissions explorer | §4.3.2, §4.6 |
| C5 | `web/Dockerfile`, `output: "standalone"`, `web/railway.toml`, up-to-date `.env.example`, `web/README.md` (settings of the GitHub App and of Clerk), specification deviations | §4.7, §4.8, §5 |

Reminders:

- Read `web/AGENTS.md` and the embedded Next.js documentation before writing.
- The logic goes into `web/lib/` as functions with injected dependencies; the routes only wire. This is what makes tests possible without network.
- Update the comments of `web/lib/acl.ts` that cite old documents of `docs/`.

### 5.4 Out of scope

- No change in `server/`, `dist/`, `tests/`, `cli/`, `.github/`.
- No billing, no member management (it stays in Clerk).
- No real creation of the GitHub App nor Clerk setting: the package documents the settings in `web/README.md` and flags points V1, V2, V3 of §6 of the plan.

### 5.5 Acceptance criteria

| No. | Command | Expected |
|---|---|---|
| C-1 | `(cd web && npm ci && npm test)` | code 0 |
| C-2 | `(cd web && npx tsc --noEmit)` | code 0 |
| C-3 | `bash web/scripts/ci.sh` | code 0; chains installation, tests, type checking and `npm run build` with dummy values |
| C-4 | `bash web/scripts/test-migrations.sh` | code 0: starts a disposable Postgres in Docker, runs `node db/migrate.mjs` twice (the second applies nothing), checks the presence of the tables `github_installations`, `github_webhook_deliveries` and of the added columns, then checks that a migration file modified afterwards makes the runner fail |
| C-5 | `docker build -t gitfacet-web:test web` | code 0 |
| C-6 | `docker run --rm --entrypoint id gitfacet-web:test -u` | a value different from `0` |
| C-7 | `grep -rn '@neondatabase' web --include='*.ts' --include='*.tsx' --include='*.json' --include='*.mjs' --exclude-dir=node_modules` | no line |
| C-8 | `test ! -e web/vercel.json && test ! -d web/app/git-token` | code 0 |
| C-9 | `grep -rnE 'etdej/git-acl-demo\|CLERK_GIT_JWT_TEMPLATE' web --exclude-dir=node_modules --exclude-dir=.next` | no line |
| C-10 | `grep -c 'standalone' web/next.config.ts` | `1` or more |

**Required tests** (checked by C-1), without any real network call:

| Subject | Cases |
|---|---|
| Internal route | exact fields of the 200 response (`workspace_id`, `workspace_slug`, `repo`, `branch`, `token`, `expires_at`); 401 without a secret or with a wrong secret; 400 on malformed `user_id` or `repo`; identical 403 for unknown repository, disabled repository, suspended installation, non-member user; in these four cases, Clerk and Postgres are called the same number of times; `refresh: true` bypasses the cache; 503 if a dependency fails |
| Application token | verifiable with the corresponding public key; RS256 algorithm; `iss` = `GITHUB_APP_ID`; lifetime of 10 minutes at most; key accepted as PEM, as PEM with literal `\n`, and as base64 |
| Installation token | request body exactly `{"repositories":["<repo_name>"],"permissions":{"contents":"write","metadata":"read"}}`; two close requests → a single call; two simultaneous requests → a single call; entry ignored less than 10 minutes before expiry; error table of §4.4 of the plan |
| `state` | wrong signature, expiry exceeded, different user, absent or different cookie → refusal |
| Installation callback | `installation_id` absent from the user's list → refusal and no write; non-administrator member of the GitHub organization → refusal; non-administrator of the Clerk organization → refusal; installation already attached to another organization → refusal; `setup_action=request` → no write; nominal case → workspace, installation and repositories written |
| Webhook | valid signature accepted; absent, malformed, wrong, or body modified by one byte → 401; same delivery received twice → processed once; each line of the table of §4.3.7 of the plan; unknown installation → 200 without write |
| Synchronization | addition, removal, renaming (recognized by `github_repo_id`), installation gone (404), several pages of results; `enabled` according to `repository_selection` |
| Organization routes | a member reads but does not modify; an administrator of another organization neither sees nor modifies anything; foreign `Origin` header refused |
| Migrations | files applied in order; modified checksum → failure |

**Visual check** (to attach to the report): screenshots of the empty dashboard, of the dashboard with one installation and two repositories, of the page of a repository with its two commands, at desktop and phone width.

---

## 6. Disjointness check

To be run by the orchestrator on each package branch, from the root. Each command must display nothing.

**Package C:**

```bash
git diff --name-only main...<branch-C> | grep -vE '^(web/|openspec/changes/saas-web-github-app/)'
```

**Package B** (compared with the A1 commit it starts from):

```bash
git diff --name-only <commit-A1>...<branch-B> \
  | grep -vE '^(server/modules/(josh-pool|tenant-saas)/|server/crates/saas/|dist/Dockerfile\.saas$|dist/saas/|tests/e2e/(run-multitenant-e2e\.sh|run-saas-live-smoke\.sh)$|tests/e2e/multitenant/|openspec/changes/saas-josh-pool/)'
```

**Package A**, in two steps. Nothing outside its scope:

```bash
git diff --name-only main...<branch-A> \
  | grep -vE '^(server/|dist/|tests/|\.github/|\.dockerignore$|examples/|README\.md$|docs/|openspec/changes/passe2-coeur-modulaire/)'
```

Nothing in the reserved areas (the A1 skeletons are the only admitted output of the second command, and only for the files `Cargo.toml`, `src/lib.rs`, `src/main.rs`):

```bash
git diff --name-only main...<branch-A> \
  | grep -E '^(docs/design/|dist/release/|dist/Dockerfile\.saas$|dist/saas/|tests/e2e/(run-multitenant-e2e\.sh|run-saas-live-smoke\.sh)$|tests/e2e/multitenant/)'
git diff --name-only main...<branch-A> \
  | grep -E '^(server/modules/(josh-pool|tenant-saas)/|server/crates/saas/)'
```

**Frozen files**, for the three branches:

```bash
git diff --name-only main...<branch> | grep -E '^(docs/design/|cli/|site/|dist/release/|openspec/specs/)'
```

## 7. Final check after merging the three packages

| No. | Command | Expected |
|---|---|---|
| F-1 | `(cd server && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked)` | code 0 |
| F-2 | `bash tests/e2e/run-core.sh && bash tests/e2e/run-oidc-e2e.sh && bash tests/e2e/run-endurance.sh && bash tests/e2e/run-multitenant-e2e.sh` | code 0 |
| F-3 | `bash web/scripts/ci.sh` | code 0 |
| F-4 | Start the `web` image and the SaaS image together, the second pointed at the first through `GITFACET_CONTROL_URL`; call `/ready` on the gateway | 200: the gateway reaches the real `/api/health` |
| F-5 | Same setup: a request for an unknown repository with a valid identity | 404, and `web` received a `POST /api/internal/repo-token` in the I4 format |

F-4 and F-5 are the only check that makes the real package B talk to the real package C. They fall to the orchestrator, before the integration step of §3.7 of the plan.
