# Security audit findings — GitFacet / git-acl

Status: December 9, 2026, audited commit `e22268e`. Method: full reading of the code (`server/`, `cli/`, `dist/`, `.github/workflows/`, `web/`, `tests/`), plus two measurements on the pinned josh-proxy image. No test suite was run.

**29 findings: 3 critical, 8 high, 14 medium, 4 low.** SEC-29 was found after the audit, on December 11, 2026 (see below). Status of the Wave 2 fixes (gateway, distribution and CI batch): see "Status of the fixes" below. Context: [`threat-model.md`](threat-model.md). Detailed fixes: [`remediation-plan.md`](remediation-plan.md).

## How to read

- **Severity.** `CRITICAL`: full compromise (the whole repository, or production) by a low-privileged attacker. `HIGH`: serious leak or outage, or design flaw to lock down before writing the code. `MEDIUM`: missing defense in depth, or limited impact. `LOW`: hardening.
- **Confidence.** `confirmed`: established by reading alone, without ambiguity, or measured. `to be confirmed by test`: the reasoning holds on reading but depends on the behavior of `git` or josh; the deciding test is named and appears in the specification of `tests/e2e/run-security.sh`.
- The cited lines are those of commit `e22268e`.

## Summary

| No. | Severity | Confidence | Title | Area |
|---|---|---|---|---|
| SEC-01 | CRITICAL | confirmed (under condition) | A fork PR can run its code with write access on `main` then deploy to production | CI/CD |
| SEC-02 | CRITICAL | confirmed | Identity spoofing: only the part of the email before `@` counts | Gateway |
| SEC-03 | HIGH | to be confirmed by test | A push can graft a hidden file designated by its identifier | Gateway |
| SEC-04 | HIGH | confirmed | A push exhausts memory before any permission check | Gateway |
| SEC-05 | HIGH | confirmed | No maximum timeout nor concurrency bound | Gateway |
| SEC-06 | HIGH | confirmed | GitHub Actions and Railway CLI not pinned | CI/CD |
| SEC-07 | HIGH | confirmed | Internal token route exposed on the Internet behind a single static secret | Web |
| SEC-08 | HIGH | confirmed | Identity token valid for one hour and replayable from one gateway to another | Gateway, CLI |
| SEC-09 | HIGH | design | GitHub App: nothing prevents linking someone else's installation or repository | Web, SaaS |
| SEC-10 | HIGH | design | No isolation between tenants in the gateway's state | Gateway, SaaS |
| SEC-11 | MEDIUM | confirmed | 404 before authentication: one can guess which repositories exist | Gateway |
| SEC-12 | MEDIUM | confirmed | Unauthenticated `/ready` triggers a call to josh on each request | Gateway |
| SEC-13 | MEDIUM | to be confirmed by test | josh's errors are returned as is to the client | Gateway |
| SEC-14 | MEDIUM | to be confirmed by test | An exotic path name pushed makes the repository inaccessible to others | Gateway |
| SEC-15 | MEDIUM | confirmed (Phase 0) | A burst of pushes saturates josh (limit of 32 packs) | Gateway, josh |
| SEC-16 | MEDIUM | confirmed (measured) | josh listens on all interfaces, the log claims the opposite | Distribution |
| SEC-17 | MEDIUM | confirmed | `docker-compose.yml` without any runtime hardening | Distribution |
| SEC-18 | MEDIUM | confirmed | Final image: full josh base, non-numeric account, no probe | Distribution |
| SEC-19 | MEDIUM | confirmed | The `dev` identity mode can be exposed on the network | Gateway |
| SEC-20 | MEDIUM | confirmed | State folder in the shared `/tmp`; rules repository without `git` isolation | Gateway |
| SEC-21 | MEDIUM | confirmed | `git` not hardened: redirects, protocols, token inherited by josh | Gateway, distribution |
| SEC-22 | MEDIUM | confirmed | Token: `nbf` ignored; public keys: size and type not bounded | Gateway |
| SEC-23 | MEDIUM | confirmed | Manual deployment of any branch, without a protected environment | CI/CD |
| SEC-24 | MEDIUM | confirmed | Web: pages open by default, no security headers, validations too broad | Web |
| SEC-25 | LOW | confirmed | Logs: injection, names of hidden folders, token displayable | Gateway |
| SEC-26 | LOW | confirmed | Gateway: miscellaneous | Gateway |
| SEC-27 | LOW | confirmed | `gfct` CLI: files, local callback, token checks | CLI |
| SEC-28 | LOW | confirmed | Distribution and dependencies: miscellaneous | Distribution, CI |
| SEC-29 | CRITICAL | confirmed | Web: any workspace member could read every file of a private repository (rights checked in the browser only) | Web |

## Status of the fixes

Update: December 9, 2026, branch `t3/wave2a-security-hardening` (batches A, B1–B5, C and F of [`remediation-plan.md`](remediation-plan.md)). Proof: `tests/e2e/run-security.sh`, 75 scenarios, all green; `T-PUSH-01/02` red before the fix (commit `e54b202`), green after.

| Status | Findings |
|---|---|
| Fixed, proven by the suite | SEC-01, 02, 03, 04, 05, 06, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 25, 26, 28 |
| Fixed on the gateway side (one-hour lifetime, `nbf`); the CLI part remains | SEC-08 → batch D |
| Outside this batch | SEC-07, 24 (web, batch E); SEC-27 (CLI, batch D: `T-CLI-01` displays a non-blocking note for the folder in 0700 as long as batch D is not merged) |
| Design requirements, without code in Wave 2 | SEC-09, 10 (the limits already take a key extensible to the tenant) |
| Fixed on December 11, 2026 (route removed), found after the audit | SEC-29 |

Leaks found by the suite during the fix, fixed in the same batch:

1. **Request for objects not advertised.** A request for objects whose identifier was not advertised to the identity is refused (`403`) instead of being relayed.
2. **Upstream body in the log.** A push refusal by the upstream (`pre-receive` hook) copied its output into the gateway's log; only the status code is now logged (`T-FUITE-04`).

Accepted deviations from the plan:

1. Without write permission, the body of a push is refused beyond 4 MiB (before any reading of the rest).
2. The pushes-per-minute limit is inactive in `dev` mode (test suites).
3. `/ready` only keeps successes in memory (5 s), never failures.
4. The existing state folder is brought back to 0700 instead of being refused (except a symbolic link or another owner).
5. `docker-compose.yml` no longer has an executable temporary memory for josh: the whole `/tmp` is without execution, and `T-CONT-05` proves that josh works this way.
6. Address of more than 8 KiB: `414`; header of 1 MiB: connection closed or `431`, the gateway stays alive (`T-JWT-15`).
7. The Railway CLI is installed as an official binary verified by checksum, and not through `npm` (the package downloads this binary without verification).
8. `zizmor` (analysis of the workflows) runs offline in CI; the `serde_yaml`/`unsafe-libyaml` dependency was migrated to maintained `yaml_serde` on December 17, 2026, and the `RUSTSEC-2024-0449` exception was removed from `deny.toml`.
9. Image: Alpine packages of the josh base updated at build time (`apk upgrade`), 0 fixable vulnerability in the `trivy` scan.

## What holds

To be preserved; the security tests must prove it and prevent any regression.

1. **Forged tokens.** Only RS256 is accepted ([identity.rs:455-472](../../server/modules/identity-oidc/src/lib.rs)): `alg: none` and HS256 (symmetric signature with the public key) are refused. The key identifier (`kid`) is only used as a table key, never in an address or a path. Issuer and audience are checked.
2. **No client data in the josh address.** The route is an exact comparison on the raw path ([proxy.rs:118-134](../../server/crates/gateway/src/proxy.rs)): double encoding, `..`, carriage returns and `@<sha><filter>.git` give 404. The head is always 40 hexadecimal characters read from josh; the filter comes from the rules, under a character allowlist ([compile.rs:45-54](../../server/crates/acl/src/compile.rs)).
3. **Hidden object requested by its identifier (read).** josh is launched with the three settings `uploadpack.allow*SHA1InWant=false` ([entrypoint.sh:24-30](../../dist/entrypoint.sh)); the gateway checks it at startup and at each advertisement and stops otherwise ([main.rs:39-65](../../server/crates/gateway/src/main.rs)). Git protocol v2 is refused.
4. **Bounded decompression** ([pktline.rs:249-258](../../server/crates/gateway/src/pktline.rs)); other encodings refused.
5. **Upstream token** passed to `git` through the environment, never as a command argument ([push.rs:556-563](../../server/crates/gateway/src/push.rs)).
6. **Responses not cached**: `Cache-Control: no-store, private` and `Vary: Authorization` everywhere ([proxy.rs:151-156](../../server/crates/gateway/src/proxy.rs)).
7. **Push**: symbolic links (unless the root opts in to intra-facet links, ADR-029), submodules and `.gitmodules` in newly pushed content are refused ([push_policy.rs:470-477](../../server/crates/acl/src/push_policy.rs)); a single branch; push options refused; temporary repository in `0700`, without hooks nor global configuration. Pre-existing upstream objects are outside this gateway check.
8. **Internal web secret** compared in constant time, refusal if absent ([route.ts:13-19](../../web/app/api/internal/repo-token/route.ts)).
9. **CLI**: PKCE S256, random `state` and `nonce`, listening on `127.0.0.1` only, HTTPS required outside the loopback.
10. **CI**: `ci.yml` runs on `pull_request` with a read-only token; Docker images pinned by digest.

---

## Critical findings

### SEC-01 — A fork PR can run its code with write access on `main` then deploy to production

- **Severity:** CRITICAL. **Confidence:** confirmed, under the condition below.
- **Where:** [cd-dist.yml:9-12, 21-22, 30, 34-43, 74-92](../../.github/workflows/cd-dist.yml); [cd-demo.yml:10-13, 31, 35-42, 59-87](../../.github/workflows/cd-demo.yml).
- **Defect.** `cd-dist` triggers when `ci` finishes (`workflow_run`). The filter `branches: [main]` applies to the **name** of the source branch: a `main` branch in a fork matches too. The job only checks `conclusion == 'success'`. It then fetches the fork's commit (`head_sha`, l.36) and **runs its `dist/assemble.sh`** (l.41) with a token that has `contents: write`, left in the runner's `git` configuration.
- **Scenario.**
  1. The attacker copies the repository, modifies `dist/assemble.sh` on the `main` branch of their copy, opens a PR.
  2. `ci` runs on the PR (the PR's `ci.yml` file can be emptied to succeed fast) and finishes successfully.
  3. `cd-dist` starts in the main repository, runs the attacker's script: theft of the token, or simple modification of the assembled folder.
  4. The job pushes the result to `main` and publishes the `dist-release` artifact.
  5. `cd-demo` downloads this artifact and deploys it with `RAILWAY_TOKEN`. The attacker's image runs in production with the upstream token and the identity secrets.
- **Condition.** CI must run on fork PRs: it is the case by default on a public repository (after approval by a maintainer for a first-time contributor); on a private repository, only if the setting "run workflows from fork pull requests" is enabled. The repository is private today, opening it is planned (ticket #12).
- **Impact.** Write on `main`, control of production, theft of all runtime secrets.
- **Fix.**
  1. In both workflows, job condition: `workflow_run.event == 'push'` **and** `workflow_run.head_branch == 'main'` **and** `workflow_run.head_repository.full_name == github.repository`.
  2. Split `cd-dist` into two jobs: `package` (read only, runs `assemble.sh`, publishes the artifact) and `publish` (write, only downloads the artifact and commits, runs no script of the repository).
  3. `persist-credentials: false` on all `actions/checkout`.
  4. `cd-demo`: `environment: production` with approval and restriction to `main`; `RAILWAY_*` secrets moved into this environment (GitHub setting, to be done by Antoine).

### SEC-02 — Identity spoofing: only the part of the email before `@` counts

- **Severity:** CRITICAL. **Confidence:** confirmed.
- **Where:** [identity.rs:134-145](../../server/modules/identity-oidc/src/lib.rs) (absence of `ORG_DOMAIN` = simple warning); [identity.rs:218-222](../../server/modules/identity-oidc/src/lib.rs) (`org_id` checked only if `OIDC_ORG_ID` is defined); [identity.rs:244-256](../../server/modules/identity-oidc/src/lib.rs) (identity = local part).
- **Defect.** Without `ORG_DOMAIN` nor `OIDC_ORG_ID`, any email verified by the issuer is accepted and reduced to what precedes `@`. It is the Clerk/Railway profile: the smoke test `smoke-clerk` ([verify-dist-and-workflows.sh:113-120](../../tests/ci/verify-dist-and-workflows.sh)) starts exactly this way.
- **Scenario.** `.org/admins.yaml` lists `etienne`. The attacker creates an account with the same issuer with `etienne@domaine-quelconque.tld` (open sign-up, or any other application of the same issuer), signs in with `gfct`, obtains a valid token. The gateway recognizes them as `etienne`: read and write of the whole repository, rules included.
- **Variant.** With `OIDC_ORG_ID` alone, two members of the same Clerk organization with different domains (`alice@client.fr`, `alice@prestataire.com`) become the same person.
- **Impact.** Takeover of anyone's role, super-admin included.
- **Fix.**
  1. Refuse to start in `oidc` if neither `ORG_DOMAIN` nor `OIDC_ORG_ID` is defined (same treatment as Google today, l.138-140).
  2. With `OIDC_ORG_ID` without `ORG_DOMAIN`: explicit warning about collisions; recommend both.
  3. Log the full email and the `sub` (stable identifier of the user at the issuer) at each authentication, for investigation.
  4. SaaS: the identity becomes (tenant, `sub`) or (tenant, full email). To be settled in the follow-up of ADR-006, point 5.

### SEC-29 — Web: any workspace member could read every file of a private repository (rights checked in the browser only)

- **Severity:** CRITICAL. **Confidence:** confirmed by reading. Found on December 11, 2026, after this audit: the route was added in `da45ce0` (December 9, 2026), after the audited commit `e22268e`.
- **Where:** `web/app/api/org/repos/[id]/raw/route.ts` (removed); its only caller was the `FilePreview` card of `web/app/explorer.tsx` (since removed).
- **Defect.** `GET /api/org/repos/<id>/raw?sha=<commit>&path=<file>` read any file with the installation token and returned its text. The server only checked that the caller belonged to the workspace that owns the repository, and that the repository was enabled. It never resolved the caller's rights in `.permissions`. The only rights check (`canRead`) ran in the explorer, in the browser, and only decided whether to *show* the preview card.
- **Scenario.**
  1. A workspace member with no rights on `hr/` opens the repository page. The explorer receives the full tree, so the path `hr/salary-grid.md` is known (names are shown by design).
  2. They call `/api/org/repos/<id>/raw?sha=<head>&path=hr/salary-grid.md` from the browser console or with their session cookie.
  3. The server answers with the file. The same works for every file, `.org/` included.
- **Impact.** Any member of a workspace reads all of a private repository, bypassing the product's core promise: you only receive what your rights let you read. It is the same exposure as a clone without filtering, for anyone with a seat.
- **Fix (done).** The route and the `FilePreview` card are removed. File contents are now only served by the read-only reader (`/<workspace>/gh/<owner>/<repo>/read/...`), which renders on the server and calls `canReadFile` (the same `resolve` as the gateway) for the signed-in person before fetching any file from GitHub. A file that is hidden and a file that does not exist get the same answer. The explorer links to the reader instead of previewing.
- **Rule, so it does not happen again.** A permission check in the browser is display only. Every server route or server component that returns repository content (file text, a tree, a diff, a search result) resolves the **caller's own** rights on the server, for the exact path, before reading the content from GitHub. "View as" or admin views never widen what the server returns. A new route of this kind needs a test showing that a member without rights gets nothing.
- **Still open (not content, lower severity).** The explorer sends every member the full tree and the text of all `.permissions` files, so the names of hidden files and the rules are visible to everyone in the workspace. This is the current design ("names stay visible"); whether it should be filtered like the gateway does (SEC-25 covers hidden folder names in logs) is to be decided.
- **Update, December 23, 2026.** The explorer is removed, so this no longer applies. Its "View as" moved to the reader ([view-as.ts](../../web/lib/view-as.ts)), for workspace admins who also administer the repository. It is resolved on the server and shows only paths that both the admin and the chosen person can read.

---

## High findings

### SEC-03 — A push can graft a hidden file designated by its identifier

- **Severity:** HIGH. **Confidence:** to be confirmed by test (`T-PUSH-01`). If the test turns red, reclassify as CRITICAL: it is a read of hidden content by a mere writer.
- **Where:** [push.rs:688-692](../../server/crates/gateway/src/push.rs) (`index-pack --stdin --fix-thin`, without checking that the pack is complete); [push.rs:774](../../server/crates/gateway/src/push.rs) (absent object → size 0, accepted); [push.rs:805-812](../../server/crates/gateway/src/push.rs) (the line `<oid> missing` is ignored); [push.rs:401-413](../../server/crates/gateway/src/push.rs) (**unfiltered** fetch of H into the same repository, after the checks); [push.rs:659-676](../../server/crates/gateway/src/push.rs) (replay by identifier).
- **Defect.** A Git file is designated by the hash of its content. The push check verifies *where* one writes, not that one *owns* what one writes. The pushed pack can contain a tree that references an absent file. At the time of the check, the object is missing and passes for a file of size 0. Then the gateway fetches H **without a filter** into the same repository: the hidden object arrives there, and the replay writes it at the path chosen by the attacker.
- **Scenario.** `bob` writes in `dev/`. He knows the identifier of the file `rh/direction/grille-salaires.md` (former access, clone from before a removal of rights, log, or trying probable contents).
  1. He crafts a commit whose tree contains `dev/vol.md` → this identifier, and sends a pack without the file.
  2. The push is accepted; `main` now contains `dev/vol.md` with the hidden content.
  3. `git pull`: `bob` reads the salary grid.
  - If the object does not exist at H, the replay fails (502): the success/failure difference also allows **confirming** a guessed content.
- **Limit.** Only the files present in the tree of H are reachable (`--depth=1` fetch). Whole trees are not (`diff-tree -r` fails on an absent tree).
- **Impact.** Read of a hidden file by any identity that has a write permission somewhere.
- **Fix.**
  1. Right after `index-pack`, **before** any unfiltered fetch: `git rev-list --objects --missing=print <new> ^<base>`; any line starting with `?` = refusal (code `format`).
  2. In `sizes`, a `missing` line becomes an error, no longer a size 0.
  3. `index-pack --strict` (checks the objects) and `--max-input-size`.
  4. Fetch H unfiltered into a **second** temporary repository, or after freezing the list of allowed objects. The repository where the check happens must never contain a hidden object.

### SEC-04 — A push exhausts memory before any permission check

- **Severity:** HIGH. **Confidence:** confirmed.
- **Where:** [push.rs:147](../../server/crates/gateway/src/push.rs) (whole body in memory, up to 2 GiB + 1 MiB); [push.rs:154-166](../../server/crates/gateway/src/push.rs) and [pktline.rs:241-264](../../server/crates/gateway/src/pktline.rs) (second copy, decompressed); [push.rs:589](../../server/crates/gateway/src/push.rs) (third copy for `git`); [config.rs:29-32](../../server/crates/gateway/src/config.rs) (default 2 GiB).
- **Defect.** The body is read entirely, then decompressed entirely, then copied, **before** knowing whether the identity has the slightest write permission. Nothing limits the number of simultaneous pushes.
- **Scenario.** A read-only member sends a few compressed `git-receive-pack` requests: 2 MB of compressed zeros become 2 GiB in memory. Three requests in parallel are enough to get the container killed by the system. Repeatable at will.
- **Impact.** Outage of the service for everyone, by any authenticated identity (and by anyone, combined with SEC-02).
- **Fix.**
  1. Refuse right away if `Content-Length` exceeds the limit.
  2. Compute the permissions **before** reading the body: without any write permission, immediate refusal.
  3. Semaphore: `GITACL_MAX_CONCURRENT_PUSHES` (default 2), otherwise 503 with `Retry-After`.
  4. Write the body to disk as a stream, with a cap, then give it to `git index-pack` through a file; delete the copies.
  5. Default of `GITACL_MAX_PUSH_BYTES` brought down to 256 MiB.

### SEC-05 — No maximum timeout nor concurrency bound

- **Severity:** HIGH. **Confidence:** confirmed.
- **Where:** [main.rs:32](../../server/crates/gateway/src/main.rs) (HTTP client without timeout); [main.rs:67-77](../../server/crates/gateway/src/main.rs) (server without any layer); [push.rs:543-605](../../server/crates/gateway/src/push.rs) and [acl_store.rs:702-719, 1028-1044](../../server/crates/core/src/acl_store.rs) (`git` subprocesses without timeout nor stop on abandonment); [acl_store.rs:274-293](../../server/crates/core/src/acl_store.rs) (global `loading` lock); [push.rs:507-511](../../server/crates/gateway/src/push.rs) (cleanup through `Drop` only).
- **Defect.**
  - Slow or silent connections kept indefinitely; unlimited number of connections.
  - A josh or an upstream that no longer answers blocks the call endlessly; the global rules lock stays held: **all** requests wait.
  - A client that disconnects during a push leaves orphan `git` processes.
  - After a hard stop, `<state_dir>/pushes/*` (which can contain hidden objects after step 9) is never cleaned up.
- **Scenario.** A few hundred open connections that send one byte per minute; or a slow upstream during a rules load.
- **Impact.** General outage, disk filled, hidden objects left on disk.
- **Fix.** Timeouts on the HTTP client (connection 5 s, idle read 60 s, without redirect); timeout and `kill_on_drop(true)` on each `git`; cap on simultaneous connections; idle timeout when reading the body; purge of `pushes/` at startup; clean stop on `SIGTERM`.

### SEC-06 — GitHub Actions and Railway CLI not pinned

- **Severity:** HIGH. **Confidence:** confirmed.
- **Where:** [ci.yml:33-34, 38, 53-54, 58, 69, 77-78, 88-89, 92, 108-109, 112, 125, 138, 140](../../.github/workflows/ci.yml); [cd-dist.yml:34, 45, 48, 67](../../.github/workflows/cd-dist.yml); [cd-demo.yml:37, 46, 55, 78](../../.github/workflows/cd-demo.yml).
- **Defect.** All actions are designated by a tag their author can move (`@v5`, `@v2`…), and `dtolnay/rust-toolchain@master` follows a branch. `npm install -g @railway/cli` takes the last published version, in the step that holds `RAILWAY_TOKEN`.
- **Scenario.** The account of a maintainer of an action or of the npm package is compromised; the next version reads `RAILWAY_TOKEN` or the write token of `cd-dist`.
- **Impact.** Identical to SEC-01, without any action on our part.
- **Fix.** Pin each action by its full commit hash (40 characters), version as a comment; exact version of `@railway/cli`; updates through Dependabot (`.github/dependabot.yml`).

### SEC-07 — Internal token route exposed on the Internet behind a single static secret

- **Severity:** HIGH (for the SaaS target; today the route returns no token). **Confidence:** confirmed.
- **Where:** [route.ts:13-38](../../web/app/api/internal/repo-token/route.ts); [proxy.ts](../../web/proxy.ts) (the authentication filter excludes `api/internal`); [github-token.ts:9-14](../../web/lib/server/github-token.ts).
- **Defect.** The web is deployed on Vercel: `/api/internal/repo-token` is reachable by the whole Internet. The only barrier is `INTERNAL_API_SECRET`, without minimum length, without rotation possible without an outage, without replay protection, without rate limiting. This route will return the GitHub tokens of **all** tenants.
- **Scenario.** The secret leaks (log, Vercel preview environment variable, developer workstation). The attacker requests a token for each registered repository, with a member `user_id` (Clerk identifiers are not secret).
- **Impact.** Read and write of all customer repositories.
- **Fix.**
  1. Today: refuse a secret of fewer than 32 characters; accept two secrets (`INTERNAL_API_SECRET` and `INTERNAL_API_SECRET_PREVIOUS`) for rotation; 404 response if the route is not enabled.
  2. Target: signed request (HMAC-SHA256 over timestamp + body, 60 s window, unique anti-replay number); distinct secrets per environment; never a production secret in previews.
  3. Better: issue the installation tokens in the gateway (which would hold the App's key), the web keeping only the database. Architecture decision to make before writing `github-token.ts`.

### SEC-08 — Identity token valid for one hour and replayable from one gateway to another

- **Severity:** HIGH in SaaS, MEDIUM in single-tenant. **Confidence:** confirmed.
- **Where:** [identity.rs:25-29](../../server/modules/identity-oidc/src/lib.rs) (`DEFAULT_MAX_LIFETIME` = 3,600 s); [identity.rs:124-130](../../server/modules/identity-oidc/src/lib.rs) (the accepted audience is the CLI's public client); [proxy.rs:323-334](../../server/crates/gateway/src/proxy.rs) (discovery document).
- **Defect.** The token proves "this person signed in with the CLI's client", not "for this gateway". Any gateway that advertises the same issuer and the same client receives a token valid elsewhere. The one-hour V1 lifetime limits the replay window, but does not bind the token to one gateway.
- **Scenario.** The attacker sets up `https://git-gitfacet.example` which publishes the discovery document of the real gateway (public values). They convince a victim to run `gfct auth login --url` towards this site. The displayed sign-in screen is the real one. `git` then sends the token to the fake site, which replays it on the real gateway for one hour.
- **Impact.** Impersonation of the victim for the lifetime of the token.
- **Fix.**
  1. Default of `OIDC_MAX_LIFETIME_SECS` is 3,600 and V1 documentation does not advertise a longer default.
  2. `gfct`: display the issuer and ask for confirmation at the first sign-in to a new host; never send a token to a host other than the one for which it was obtained (already the case through the credential helper, to be tested).
  3. Target: one OAuth client per gateway, or exchange of the identity token for a short token signed for the gateway (`aud` = address of the gateway).

### SEC-09 — GitHub App: nothing prevents linking someone else's installation or repository

- **Severity:** HIGH. **Confidence:** design flaw; the code does not exist yet.
- **Where:** [0001_workspaces.sql:12-20](../../web/db/migrations/0001_workspaces.sql); [github-token.ts](../../web/lib/server/github-token.ts); absence of `/api/github/webhook`.
- **Defects of the current schema.**
  1. `github_app_installation_id` is a simple column: nothing keeps the proof that the tenant administers this installation.
  2. `github_repo` is globally unique: the first tenant that registers `acme/secret` blocks it for its real owner (squatting), and will know that it exists if the registration fails.
  3. The repository is identified by its name, not by its GitHub number: after a rename or a transfer, someone else can recreate the name and inherit the association.
- **Scenario to forbid.** GitHub sends the user back to `…/setup?installation_id=123` after the installation. If the web records this number as is, an attacker calls the same address with the installation number of another organization (the numbers are sequential) and obtains tokens for its repositories.
- **Requirements (specification, see the plan § 7).**
  1. **Linking an installation.** Clerk session with the organization administrator role; signed `state` parameter, tied to the user, to the organization and to a duration; GitHub sign-in of the user ("user-to-server" token); `GET /user/installations` (all pages) must contain the number; then `GET /user/installations/{id}/repositories` must contain the repository with `permissions.admin = true`. **Never** a link from the URL parameter alone nor from a webhook. The user token is thrown away immediately.
  2. **Schema.** Table `github_installations(installation_id, workspace_id, account_id, account_login, verified_by, verified_at, suspended_at)`; `workspace_repos` gains `github_repo_id bigint` (stable number); uniqueness applies to `github_repo_id`, and is only granted after proof.
  3. **Installation tokens.** Requested with `repository_ids: [<id>]` (a single repository) and `permissions: {contents: write, metadata: read}`; kept in memory only, key (tenant, repository); usage duration ≤ 50 min; never logged nor written to the database.
  4. **Webhook `/api/github/webhook`.** Signature `X-Hub-Signature-256` verified by HMAC-SHA256 over the **raw body**, constant-time comparison, refusal if the secret is absent; deduplication by `X-GitHub-Delivery`; allowlist of events (`installation`, `installation_repositories`, `repository`); a webhook can **remove** an access (uninstallation, suspension, repository removed, renamed, transferred), never create one.

### SEC-10 — No isolation between tenants in the gateway's state

- **Severity:** HIGH. **Confidence:** design flaw; without effect in single-tenant.
- **Where:** [acl_store.rs:274-293](../../server/crates/core/src/acl_store.rs) (caches indexed by head, tree, or (head, identity)); [proxy.rs:40](../../server/crates/gateway/src/proxy.rs) (advertisements table); [push.rs:514-539](../../server/crates/gateway/src/push.rs) (`<state_dir>/pushes/`); [acl_store.rs:683-700](../../server/crates/core/src/acl_store.rs) (single `<state_dir>/acl.git`).
- **Defect.** No key carries the tenant. Two repositories of two organizations would share rules caches, computed views, advertisements table and rules repository. The identity `alice` of tenant A would be the `alice` of tenant B.
- **Scenario.** Two repositories created from the same template have the same head commit: the view computed for `alice` at A is served to `alice` at B.
- **Requirements.**
  1. Every cache key starts with the tenant identifier (`TenantContext.id` of ADR-003).
  2. One josh process, one cache folder (`/cache/josh/<id>`) and one state folder per tenant, in `0700`; never a shared josh.
  3. The identity is always the pair (tenant, person).
  4. Unknown repository, repository of another tenant and repository without permission give **the same response** (see SEC-11).
  5. Resource bounds per tenant (memory, simultaneous pushes, disk): a tenant must not be able to starve the others.
  6. Mandatory test before putting into service: two tenants, same user names, same heads, no cross leak.

---

## Medium findings

### SEC-11 — 404 before authentication: one can guess which repositories exist

- **Severity:** MEDIUM (low in single-tenant, high in SaaS). **Confidence:** confirmed.
- **Where:** [proxy.rs:263-270](../../server/crates/gateway/src/proxy.rs).
- **Defect.** An unknown path gives 404 without a token; the served repository gives 401. The difference reveals the name of the repository to an anonymous user. The scenario catalog (L13) nevertheless asks for "404 **after** authentication".
- **Scenario.** In SaaS, walk through `/<org>/<repo>.git/info/refs` without a token: 401 = the repository exists.
- **Fix.** For any address that has the shape of a Git service (`…/info/refs`, `…/git-upload-pack`, `…/git-receive-pack`), authenticate first (401 for an anonymous user), answer 404 afterwards. In SaaS, same response for "unknown" and "not yours".

### SEC-12 — Unauthenticated `/ready` triggers a call to josh on each request

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [proxy.rs:344-363](../../server/crates/gateway/src/proxy.rs).
- **Defect.** Each anonymous call to `/ready` reads the head from josh, which can query the upstream with the service token.
- **Scenario.** A few thousand requests per second on `/ready`: josh saturated, GitHub API quota consumed.
- **Fix.** Keep the result in memory for 5 s; never run two probes at the same time.

### SEC-13 — josh's errors are returned as is to the client

- **Severity:** MEDIUM. **Confidence:** to be confirmed by test (`T-FUITE-03`).
- **Where:** [proxy.rs:528-538](../../server/crates/gateway/src/proxy.rs).
- **Defect.** On `git-upload-pack`, the code and body of josh's response are relayed whatever the code. An error message from josh can contain the filter (hence names of hidden folders), the address of the upstream or an internal path.
- **Scenario.** Cause a josh error (malformed object request after a valid advertisement) and read the body.
- **Fix.** If josh's code is not 200: log, return the gateway's generic 502 response ([proxy.rs:183-189](../../server/crates/gateway/src/proxy.rs)).

### SEC-14 — An exotic path name pushed makes the repository inaccessible to others

- **Severity:** MEDIUM. **Confidence:** to be confirmed by test (`T-PUSH-03`).
- **Where:** [compile.rs:45-54, 150-177](../../server/crates/acl/src/compile.rs); [periods.rs:379](../../server/crates/acl/src/periods.rs); [proxy.rs:212-218](../../server/crates/gateway/src/proxy.rs); no matching check in [push_policy.rs](../../server/crates/acl/src/push_policy.rs).
- **Defect.** The filter only accepts `[A-Za-z0-9._/-]`. The push, for its part, accepts a `.permissions` in a folder named with a space or an accent, or the move of a file so named into a closed folder. From then on the filter of every concerned identity no longer compiles: 500 "règles non compilables" (rules cannot be compiled).
- **Scenario.** `alice`, admin of `dev/`, pushes `dev/à voir/.permissions`. All non-admins receive 500 until a super-admin fixes it.
- **Fix.** At push, refuse (code `format`) any `.permissions` whose folder does not pass `compile::check`, and any move into a more closed folder of a file whose path does not pass it. Unit test: any rule accepted at push compiles.

### SEC-15 — A burst of pushes saturates josh (limit of 32 packs)

- **Severity:** MEDIUM. **Confidence:** confirmed by Phase 0 (scenario 19).
- **Where:** josh-proxy r26.08.28; [entrypoint.sh:68-69](../../dist/entrypoint.sh) (`--gc`: repack at startup then every 60 min); ticket #16.
- **Defect.** Each push adds two packs to josh's internal repository. Beyond 32, every push fails on the client side **although it arrived in the upstream**. Sixteen pushes in less than an hour are enough.
- **Scenario.** A writer pushes 17 times in a row: nobody can push anymore until the next repack or restart.
- **Fix.** Background task in the all-in-one mode: count the packs and run the repack measured as safe in Phase 0 (`git repack -d -n -l --cruft --no-write-bitmap-index` with `GIT_ALTERNATE_OBJECT_DIRECTORIES`, never `repack -a -d`) beyond 16; limit of pushes per identity and per minute; `/ready` goes to 503 beyond 28.

### SEC-16 — josh listens on all interfaces, the log claims the opposite

- **Severity:** MEDIUM. **Confidence:** confirmed by measurement (`netstat` in the pinned image: `:::18000`). josh-proxy has no listen address option.
- **Where:** [entrypoint.sh:68-71](../../dist/entrypoint.sh).
- **Defect.** josh is reachable by anything that reaches the container on port 18000: other containers of the same Docker network, other services of the same Railway project, other pods. josh applies no `.permissions` rule. The log writes `127.0.0.1`.
- **Scenario.** A compromised neighboring service talks to josh: if the upstream repository is public or if a service token leaked, it reads everything without a filter; in all cases it reaches josh's query interface and pages.
- **Fix.** Launch josh with `--require-auth` when an upstream token is configured; fix the log; document "only publish the gateway's port"; test `T-CONT-04` (port 18000 is not published; without a token, josh answers 401). Eventually: josh in a separate container on an internal network (composed mode).

### SEC-17 — `docker-compose.yml` without any runtime hardening

- **Severity:** MEDIUM. **Confidence:** confirmed; josh's default log level remains to be measured.
- **Where:** [docker-compose.yml:45-58](../../dist/docker-compose.yml) and the whole file.
- **Defect.** No service has `read_only`, `cap_drop`, `security_opt: no-new-privileges`, `tmpfs`, memory or process limit, nor health probe. The `josh` service has no `RUST_LOG`: according to the Dockerfile comment (l.36), josh then logs everything, which can include the authentication headers.
- **Fix.** Add these settings to both profiles; `RUST_LOG=info` and `init: true` on `josh`.

### SEC-18 — Final image: full josh base, non-numeric account, no probe

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [Dockerfile:16, 24, 28-29, 34](../../dist/Dockerfile).
- **Defect.**
  - The final image is the whole josh image (Alpine 3.22, `git`, s6 supervisor, shell): its flaws are ours, and their fix depends on josh's pace.
  - `USER git` is a name: orchestrators that require "non-root" (`runAsNonRoot`) cannot verify it.
  - No `HEALTHCHECK`. Files with the "setuid" bit not removed.
  - `apk add musl-dev` without a version (build stage only).
- **Fix.** `USER 2001:2001`; `HEALTHCHECK` on `/healthz`; removal of the setuid/setgid bits; `trivy` scan in CI with a dated exceptions list; follow josh's versions (r26.12.04 exists).

### SEC-19 — The `dev` identity mode can be exposed on the network

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [main.rs:27-31](../../server/crates/gateway/src/main.rs); [identity.rs:329-340](../../server/modules/identity-oidc/src/lib.rs); [entrypoint.sh:33-35, 58](../../dist/entrypoint.sh).
- **Defect.** In `dev`, the user name is authoritative. The gateway then listens on `0.0.0.0` with a mere warning.
- **Scenario.** A demonstration deployment left in `dev`: `git clone https://etienne:x@host/…` gives the whole repository.
- **Fix.** In `dev`, refuse to start if the listen address is not local, except with `GITACL_DEV_ALLOW_REMOTE=1` (used by the suites and the smoke tests in a container).

### SEC-20 — State folder in the shared `/tmp`; rules repository without `git` isolation

- **Severity:** MEDIUM outside a container, LOW in a container. **Confidence:** confirmed.
- **Where:** [config.rs:111-113](../../server/crates/gateway/src/config.rs); [acl_store.rs:683-719](../../server/crates/core/src/acl_store.rs).
- **Defect.** Default `/tmp/git-acl`, created without explicit permissions, without checking the owner. The `git` commands of `acl.git` read the global and system configuration and do not have `core.hooksPath=/dev/null` (unlike the push repositories).
- **Scenario.** On a shared machine, another account creates `/tmp/git-acl/acl.git` before the first startup, with a configuration that runs a command: code execution under the gateway's account, which holds the upstream token.
- **Fix.** Create in `0700`, check owner and permissions, refuse a symbolic link; a single hardened `git` command builder for both repositories.

### SEC-21 — `git` not hardened: redirects, protocols, token inherited by josh

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [entrypoint.sh:24-30, 45-47, 68-69](../../dist/entrypoint.sh); [push.rs:543-566](../../server/crates/gateway/src/push.rs); [acl_store.rs:702-719](../../server/crates/core/src/acl_store.rs).
- **Defect.**
  - Neither the gateway nor josh disable HTTP redirects (`http.followRedirects`) nor the `file` and `ext` protocols: a redirect from the upstream would carry the authorization header to another host.
  - `GITACL_UPSTREAM_TOKEN`, `GITHUB_TOKEN` and `OIDC_CLI_CLIENT_SECRET` are exported to josh and to all its subprocesses, which do not need them.
  - The gateway's `git` subprocesses inherit the whole environment.
- **Fix.** Three more settings in `GIT_CONFIG_*` (`http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`); `GIT_ALLOW_PROTOCOL=http:https`; josh launched through `env -u` without these variables; `env_clear()` then an allowlist for the gateway's `git` commands.

### SEC-22 — Token: `nbf` ignored; public keys: size and type not bounded

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [identity.rs:171-183](../../server/modules/identity-oidc/src/lib.rs) (`Claims` without `nbf`); [identity.rs:491-494](../../server/modules/identity-oidc/src/lib.rs); [identity.rs:374-427](../../server/modules/identity-oidc/src/lib.rs).
- **Defect.**
  - A token dated in the future (`nbf`, "not valid before") is accepted.
  - The discovery and keys responses are read without a maximum size, redirects followed.
  - Any key of the JWKS (the issuer's published set of public keys) is loaded, whatever its type or size.
  - The refresh lock is held during the network call; during the 30 s delay, an unknown `kid` gives 503: a burst of fake tokens can delay taking a key rotation into account.
- **Fix.** Check `nbf` (60 s tolerance); response limited to 1 MiB, without redirect; only keep RSA signing keys of at least 2,048 bits, 16 at most; unknown `kid` during the delay → 401 if the keys were loaded less than 30 s ago.

### SEC-23 — Manual deployment of any branch, without a protected environment

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [cd-demo.yml:14-19, 31, 44-53](../../.github/workflows/cd-demo.yml); [cd-dist.yml:13-19](../../.github/workflows/cd-dist.yml).
- **Defect.** Anyone with write permission on the repository can run `cd-demo` by hand on any branch: the branch is assembled and deployed to production. The artifact passed from `cd-dist` to `cd-demo` has neither a verified checksum nor a provenance attestation.
- **Fix.** Refuse manual triggering outside `refs/heads/main`; protected `production` environment; SHA-256 checksum of the artifact computed by `cd-dist` and verified by `cd-demo`.

### SEC-24 — Web: pages open by default, no security headers, validations too broad

- **Severity:** MEDIUM. **Confidence:** confirmed.
- **Where:** [proxy.ts](../../web/proxy.ts); [next.config.ts](../../web/next.config.ts); [repo-token.ts:25](../../web/lib/repo-token.ts); [0001_workspaces.sql:5-8, 16](../../web/db/migrations/0001_workspaces.sql); `git-token/page.tsx:38` (removed); [package.json](../../web/package.json); [ci.yml](../../.github/workflows/ci.yml).
- **Defect.**
  1. `clerkMiddleware()` protects nothing by default: each page must remember to call `auth.protect()`. A forgotten page is public.
  2. No security header: no content policy (CSP), no ban on display in a frame, no `Strict-Transport-Security`. `/git-token` displays an identity token in the page.
  3. The expression that validates a repository, in TypeScript as in SQL, accepts `..` and `.` as owner or name.
  4. `workspaces.slug` has neither a format nor reserved words (`api`, `healthz`, `ready`, `.well-known`) although it will become an address segment.
  5. `cn` (^0.5.2) is a small, little-known third-party package, imported by all the components (`web/components/ui/*`, `web/lib/utils.ts`) and therefore run in production, with an open version range. `shadcn` is a code generation tool listed in the runtime dependencies.
  6. `web/` is neither built, nor tested, nor analyzed by CI.
  7. `/git-token` displays the raw text of an error.
- **Fix.** Protection by default with a list of public routes; headers in `next.config.ts`; tightened expressions; constraint and reserved words on `slug` (new migration); `cn` replaced by the usual local function (`clsx` + `tailwind-merge`) in `web/lib/utils.ts`, `shadcn` as a development dependency; `web` CI job.

---

## Low findings

### SEC-25 — Logs: injection, names of hidden folders, token displayable

- **Where:** [identity.rs:468](../../server/modules/identity-oidc/src/lib.rs) and [proxy.rs:274](../../server/crates/gateway/src/proxy.rs) (the token's `kid`, chosen by the attacker, is written as is: line breaks and terminal sequences possible); [config.rs:9-27](../../server/crates/gateway/src/config.rs) (`Debug` on `Config`, which contains the upstream authorization header); [proxy.rs:375, 510](../../server/crates/gateway/src/proxy.rs) (full filter in the log, hence names of the hidden folders); [acl_store.rs:862-866](../../server/crates/core/src/acl_store.rs) (josh body not truncated).
- **Fix.** `Secret` type whose display renders `***`; untrusted text written with `{:?}` and truncated to 200 characters; filter replaced by its length and its hash at the `info` level (full text at the `debug` level); josh body truncated to 300 characters everywhere.

### SEC-26 — Gateway: miscellaneous

1. [proxy.rs:309-321](../../server/crates/gateway/src/proxy.rs): without `PUBLIC_URL`, the discovery document reuses the client's `Host` header. Require `PUBLIC_URL` in `oidc`.
2. [proxy.rs:327](../../server/crates/gateway/src/proxy.rs): `bearer_methods_supported: ["header"]` whereas the gateway only accepts Basic.
3. [proxy.rs:332-334](../../server/crates/gateway/src/proxy.rs): `gitfacet_cli_client_secret` is published without authentication. Acceptable only for a "desktop application" client whose secret is not really one (Google); write it in the documentation and warn at startup.
4. [acl_store.rs:755-773](../../server/crates/core/src/acl_store.rs): reading of the rules files without a maximum size (the push limits to 64 KiB, not a commit made directly in the upstream).
5. [identity.rs:193-257](../../server/modules/identity-oidc/src/lib.rs): additions on `exp` and `iat` without a guard against overflow.
6. [push.rs:860-877](../../server/crates/gateway/src/push.rs): the author and signer of a pushed commit are not matched with the identity. **Fixed (Q-67):** the gateway rewrites the author and committer, and the tagger of an annotated tag, with the authenticated identity ([push/author.rs](../../server/crates/gateway/src/push/author.rs)). It also records the authenticated person of each push and merge in an audit event on its standard output ([observability](../observability.md#audit-event)); retention and immutability come from the operator's log sink. Upstream history and signed commits remain GitHub's source of truth; GPG/SSH verification and historical GDPR author scrubbing are outside V1.
7. [main.rs:74-76](../../server/crates/gateway/src/main.rs): clean stop on `Ctrl-C` only, not on `SIGTERM`.

### V1 boundary decisions

The gateway is the configured Git remote. Direct upstream GitHub access is a customer responsibility, and a leaked upstream credential is rotated with the standard GitHub revocation and replacement procedure. Governance remains in `.permissions` and `.org/` files; V1 has no product approval workflow. Read and operator audit logs and indirect side-channel leakage follow the GitHub baseline. Git LFS is unsupported in V1, and pre-existing symlinks, submodules and unsafe filenames are outside the gateway's historical scope.

### SEC-27 — `gfct` CLI: files, local callback, token checks

1. [store.rs:63-83](../../cli/src/store.rs): configuration folder created without `0700`; temporary file with a predictable name, opened without `create_new` nor refusal of symbolic links; permissions not checked on reading.
2. [login.rs:417-459](../../cli/src/login.rs): a malformed local request, or one with a wrong `state`, **interrupts the sign-in** (l.428, 443): any open web page can make it fail. The `error` parameter is handled before the verification of `state` (l.438-442) and its text is displayed in the terminal. `read_line` without a limit (l.421).
3. [login.rs:112-122, 325-330](../../cli/src/login.rs): the CLI checks `nonce` and `aud`, not `iss` nor `exp`.
4. [login.rs:87-92](../../cli/src/login.rs): HTTP redirects followed, HTTPS not enforced on the HTTP client.
5. [login.rs:227](../../cli/src/login.rs): the renewal address read from `hosts.json` is used without revalidation.
6. [credential.rs:93-94](../../cli/src/credential.rs): `username=` and `password=` written to `git` without refusing line breaks.
7. No file lock during a renewal: two simultaneous `git` processes can overwrite each other.
- **Fix.** See the plan § 5.

### SEC-28 — Distribution and dependencies: miscellaneous

1. [.dockerignore](../../.dockerignore): does not exclude `**/.env*`.
2. [assemble.sh:46](../../dist/assemble.sh): copies `server/crates` with the test RSA keys (`tests/fixtures/*.pem`) into `dist/release`: to be declared in the exceptions list of the secret detectors.
3. [versions.env](../../dist/versions.env): cites a `cd-image.yml` workflow that does not exist.
4. Resolved on December 17, 2026: ACL YAML parsing and serialization use maintained `yaml_serde`; `serde_yaml`, `unsafe-libyaml`, and the `RUSTSEC-2024-0449` exception were removed.
5. josh-proxy pinned at r26.08.28; r26.12.04 exists.
6. No `CODEOWNERS`, no Dependabot, no branch protection described in the repository.
7. The CLI is not analyzed by `clippy` in CI.
