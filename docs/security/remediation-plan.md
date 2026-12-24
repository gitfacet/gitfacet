# Remediation plan — Wave 2 specification (`Opus-Sec`)

Status: December 9, 2026, base `e22268e`. This document says **what to modify, where, and how to prove it**. The findings (`SEC-xx`) are described in [`audit-findings.md`](audit-findings.md), the context in [`threat-model.md`](threat-model.md).

Three code deliverables are expected:

1. the fixes, by batch (§ 2 to § 6);
2. the `tests/e2e/run-security.sh` suite (§ 8);
3. the security gates in `.github/workflows/ci.yml` (§ 9).

## 1. Working rules

1. **Tests first.** For each finding marked "red expected" in § 8, write the test, see it fail on `e22268e`, then fix. A "to be confirmed" test that is green right away stays in the suite as a safeguard, and the finding is reclassified in `audit-findings.md`.
2. **One batch = one PR**, in the order of the table. Batch A touches no Rust code and goes first.
3. **Do not break what exists.** `cargo test` (`server/`, `cli/`), `tests/run.sh`, `tests/e2e/run-core.sh`, `tests/e2e/run-oidc-e2e.sh` and `tests/ci/verify-dist-and-workflows.sh` stay green. The test adaptations required by a fix are listed with it.
4. **Conflicts on `server/crates/*`.** Other Wave 2 workstreams move this code (ADR-003). Rules:
   - all new code goes into a **new file** (`server/crates/gateway/src/limits.rs`, `server/crates/gateway/src/gitcmd.rs`);
   - in existing files, short and local modifications, one function at a time;
   - no renaming, no moving, no mass reformatting;
   - announce the touched functions to the coordinator (list in § 11) before starting.
5. **Fail closed.** In case of doubt or error, the gateway refuses. No silent fallback.
6. **No secret in an error message, a log or a test.** The test values are recognizable markers (§ 8.2).
7. **Safe defaults, explicit setting to relax.** Any new environment variable is added to the table of `server/README.md`.

### Order of the batches

| Batch | Content | Findings | Priority |
|---|---|---|---|
| A | GitHub workflows | SEC-01, 06, 23 | Blocking, before any opening of the repository |
| B1 | Identity | SEC-02, 08, 19, 22 | Blocking |
| B2 | Push | SEC-03, 04, 14 | Blocking |
| B3 | Availability | SEC-05, 12, 15 | High |
| B4 | Responses and logs | SEC-11, 13, 25, 26 | Medium |
| B5 | `git` and state folder | SEC-20, 21 | Medium |
| C | Image and container | SEC-16, 17, 18, 28 | High |
| D | `gfct` CLI | SEC-27, 08 (CLI part) | Medium |
| E | Existing web | SEC-07, 24 | Medium |
| F | Security suite and CI gates | all | Written along the batches, finalized last |

Findings SEC-09 and SEC-10 are design requirements (§ 7): no code in Wave 2, but nothing that is written must contradict them.

### New environment variables

| Variable | Default | Role |
|---|---|---|
| `GITACL_MAX_PUSH_BYTES` (existing) | 268,435,456 (256 MiB, instead of 2 GiB) | Maximum size of a decompressed push |
| `GITACL_MAX_CONCURRENT_PUSHES` | 2 | Pushes processed at the same time |
| `GITACL_MAX_CONNECTIONS` | 256 | Requests in progress at the same time |
| `GITACL_GIT_TIMEOUT_SECS` | 120 | Maximum duration of a `git` command |
| `GITACL_UPSTREAM_TIMEOUT_SECS` | 60 | Maximum inactivity on a call to josh |
| `GITACL_PUSHES_PER_MINUTE` | 6 | Pushes accepted per identity and per minute |
| `GITACL_DEV_ALLOW_REMOTE` | absent | `1`: allows `dev` mode outside the loopback (suites only) |
| `OIDC_MAX_LIFETIME_SECS` (existing) | 3,600 (instead of 86,400) | Maximum lifetime of a token |
| `OIDC_ALLOW_ANY_VERIFIED_EMAIL` | absent | `1`: allows startup without `ORG_DOMAIN` nor `OIDC_ORG_ID` (suites only) |

---

## 2. Batch A — GitHub workflows (SEC-01, SEC-06, SEC-23)

### A1. `.github/workflows/cd-dist.yml`

1. Permissions at the workflow level: `contents: read`.
2. Two jobs instead of one:
   - **`package`** (`contents: read`): checkout, `assemble.sh`, Docker build, quick check, computation of the `sha256sum` of the assembled tree into `DIST_SHA256SUMS`, upload of the `dist-release` artifact.
   - **`publish`** (`needs: package`, `permissions: contents: write`): checkout of `main`, download of the artifact, commit, `git push`. **Runs no script of the repository.**
3. Condition of both jobs:

   ```yaml
   if: >-
     (github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main') ||
     (github.event.workflow_run.conclusion == 'success' &&
      github.event.workflow_run.event == 'push' &&
      github.event.workflow_run.head_branch == 'main' &&
      github.event.workflow_run.head_repository.full_name == github.repository)
   ```
4. `actions/checkout`: `persist-credentials: false` in `package`. In `publish`, the token is needed to push: keep it, but this job runs no code of the repository.
5. Line 40: pass `head_sha` through `env:` (`SOURCE_COMMIT: ${{ … }}`) instead of interpolating it in the script.

### A2. `.github/workflows/cd-demo.yml`

1. Same condition as A1 (with `workflows: [cd-dist]`).
2. `environment: production` on the `deploy` job.
3. Verify `DIST_SHA256SUMS` after downloading the artifact (`sha256sum -c`).
4. Line 78: exact version, for example `npm install --no-audit --no-fund --ignore-scripts -g @railway/cli@<version>`; note the current version at the time of the fix and write it in clear.
5. Manual trigger: remove the local re-assembly (l.48-53); a manual deployment redeploys the `dist/release` already present on `main`.

### A3. Pinning (the three workflows)

1. Replace each `uses: owner/action@tag` with `uses: owner/action@<40-character hash> # vX.Y.Z`. Obtain the hash this way: `gh api repos/<owner>/<action>/commits/<tag> --jq .sha`. **Do not copy a hash from memory.**
2. `dtolnay/rust-toolchain@master` → commit hash; the Rust version stays set by `toolchain: ${{ env.RUST_TOOLCHAIN }}`.
3. Create `.github/dependabot.yml`: ecosystems `github-actions` (`/`), `cargo` (`/server`, `/cli`), `npm` (`/web`, `/tests/idp`), `docker` (`/dist`), weekly frequency.
4. Create `.github/CODEOWNERS`: `/.github/`, `/dist/`, `/server/crates/gateway/src/identity.rs`, `/docs/security/` → the owner of the repository.

### A4. Adapt `tests/ci/verify-dist-and-workflows.sh`

The script checks today `permissions.contents == write` on `cd-dist`. Replace it with: workflow level read-only; `publish` job with write; presence of the three conditions of A1 in `cd-dist` and `cd-demo`; **no `uses:` without a 40-character hash** in `.github/workflows/*.yml`; no `npm install -g` without `@version`. Keep the existing invariants (`actions: read` with `run-id`, `push: false`, `include-hidden-files: true`, `dtolnay/rust-toolchain` present in `e2e-core` and `e2e-oidc-cli`).

---

## 3. Batch B — Gateway (`server/`)

### B1. Identity — `server/crates/gateway/src/identity.rs`

| # | Finding | Modification |
|---|---|---|
| B1.1 | SEC-02 | In `ProviderConfig::from_env` (l.134-145): if `org_domain` **and** `org_id` are absent → `bail!("configuration invalide : ORG_DOMAIN ou OIDC_ORG_ID est obligatoire")` ("invalid configuration: ORG_DOMAIN or OIDC_ORG_ID is mandatory"), except with `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` (`warn` warning at each startup). |
| B1.2 | SEC-02 | If `org_id` alone: `warn!` "two emails of different domains with the same local part are the same person". |
| B1.3 | SEC-02 | `Claims` (l.171-183): add `sub: Option<String>`. In `proxy.rs:271-272`, after `Verdict::Person`, log `info!(user, sub, email_domain)` (never the token). Requires an enriched `Verdict::Person` or a separate structure: choose the most local solution. |
| B1.4 | SEC-22 | `Claims`: add `nbf: Option<i64>`. In `check_claims`: `nbf > now + CLOCK_SKEW` → refusal "jeton pas encore valable" (token not yet valid). |
| B1.5 | SEC-22 | `get_json` (l.418-427): read as a stream and refuse beyond 1 MiB; client built with `.redirect(reqwest::redirect::Policy::none())` (l.350-353). |
| B1.6 | SEC-22 | `refresh_keys` (l.374-416): only keep the keys `kty == "RSA"`, `use` absent or `"sig"`, `alg` absent or `"RS256"`, modulus of at least 2,048 bits; 16 keys at most; a JWKS without any retained key = failure (the old keys stay). |
| B1.7 | SEC-22 | `key_for` (l.429-453): during the 30 s delay, if the last load **succeeded**, an unknown `kid` returns `Refused` (401), not `Unavailable` (503). |
| B1.8 | SEC-08 | `DEFAULT_MAX_LIFETIME` (l.25-29) → 3,600. |
| B1.9 | SEC-26.5 | `check_claims`: `checked_add` / `checked_sub` on `exp`, `iat`; overflow = refusal. |
| B1.10 | SEC-19 | `main.rs:27-31`: in `dev`, if `cfg.listen.ip()` is not a loopback address and `GITACL_DEV_ALLOW_REMOTE != "1"` → startup error. |

**Tests to adapt in the same commit:**

- `tests/ci/verify-dist-and-workflows.sh`: `smoke-clerk` receives `-e OIDC_ORG_ID=org_test`; `smoke-dev` receives `-e GITACL_DEV_ALLOW_REMOTE=1`.
- `tests/e2e/run-oidc-e2e.sh`: `start_gw` receives `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` **or** (better) `ORG_DOMAIN=<domain of the emails signed by the suite>`; any long-lived test token sets an explicit test-only override and is never the V1 production default; R4 stays as is.
- `tests/e2e/compose.yaml`: `passerelle` service in `dev` in a container → `GITACL_DEV_ALLOW_REMOTE: "1"`.
- `dist/railway/README.md`, `server/README.md`: `OIDC_ORG_ID` or `ORG_DOMAIN` mandatory; default lifetime 1 h.
- **Current production**: check before deployment that the Railway service has `OIDC_ORG_ID` or `ORG_DOMAIN` (without either, the gateway still starts, logs an info line, and restricts access to `.org/users.yaml`), and `OIDC_MAX_LIFETIME_SECS=3600` (otherwise tokens exceeding the V1 one-hour ceiling are refused; see § 12).

Unit tests to add (`identity.rs`, `tests` module): startup refused without domain nor organization; future `nbf` refused; JWKS with an EC key or a 1,024-bit RSA key ignored; `exp = i64::MAX` refused without panic.

### B2. Push — `server/crates/gateway/src/push.rs`, `server/crates/acl/src/push_policy.rs`

| # | Finding | Modification |
|---|---|---|
| B2.1 | SEC-03 | `Work::index_pack` (l.688-692): `["index-pack", "--stdin", "--fix-thin", "--strict", "--max-input-size=<max_push>"]`. Check that `--strict` does not reject the legitimate pushes of the suites (zero-padding of modes, etc.); in case of false refusals, use `--strict=<list>` limited to the safe checks and document it. |
| B2.2 | SEC-03 | New method `Work::assert_complete(new, base)` called in `run_push` **right after step 6** (l.338-343), hence before step 9: `git rev-list --objects --missing=print <new> [^<base>]`. Any line starting with `?` → `refuse(Code::Format)` with the fixed message "paquet incomplet" (incomplete pack) (without object identifier). When `base` is absent (first push), no exclusion. |
| B2.3 | SEC-03 | `Work::sizes` (l.792-815): a `<oid> missing` line returns `Err`. `Work::entry` (l.774): replace `unwrap_or(0)` with an error if the identifier is not in the table. |
| B2.4 | SEC-03 | Step 9 (l.401-413): the unfiltered fetch of H is done in a **second** `Work` (`Work::new` again). The commits to replay are transferred there through `git fetch <path of the first repository> <new>` **after** B2.2: the first repository is complete, so this transfer only brings objects that the client really provided or already sees. The replay and the `git push` start from the second repository. |
| B2.5 | SEC-03 | After the replay, safeguard: for each replayed change, the written identifier must belong to the set of objects listed by `rev-list --objects <new> ^<base>` in the first repository. Otherwise internal error, nothing is pushed. |
| B2.6 | SEC-04 | `receive` (l.130-236): before reading the body, (a) refuse if `Content-Length` > `max_push + COMMANDS_SLACK`; (b) compute the permissions at H (already done further down, l.273-301: move this computation up) and refuse `non-autorise` if the identity has no write permission, without reading the body; (c) take a permit of the `GITACL_MAX_CONCURRENT_PUSHES` semaphore through `try_acquire`; failing that 503 + `Retry-After: 5`. |
| B2.7 | SEC-04 | Reading of the body as a stream into a file of the temporary repository (`<work>/incoming`, `0600`), capped; if `Content-Encoding: gzip`, streamed decompression into `<work>/incoming.plain`, capped. The commands are read at the head of the file (they fit in `COMMANDS_SLACK`); the pack is given to `git index-pack` through `stdin` opened on the file, at the right position. Remove the `to_vec()` copies (`pktline.rs:247`, `push.rs:589` for this path). Idle timeout of 30 s between two received blocks. |
| B2.8 | SEC-04 | `config.rs:29-32`: default of `max_push_bytes` at 256 MiB. |
| B2.9 | SEC-14 | `push_policy.rs`, `check_push`: (a) any created or modified `.permissions` whose folder does not pass `acl::compile::check` → refusal `format : nom de dossier non pris en charge` (unsupported folder name); (b) any file whose path does not pass `check` and that appears in a folder whose readers are a strict subset of those of its original folder (case of the move into a closed folder, `periods.rs:359-383`) → same refusal. Expose `check` as `pub` if needed. |
| B2.10 | SEC-14 | Property test in `server/crates/acl/tests/`: for any push accepted by `check_push` on the test data set, `compile` and `view` succeed for each identity. |
| B2.11 | SEC-15 | Limit per identity: `GITACL_PUSHES_PER_MINUTE` (sliding window in memory, table bounded to 4,096 identities). Exceeded → readable Git refusal "trop de pushs, réessayez dans une minute" (too many pushes, try again in a minute). |

**Beware of the existing suite**: `C12` (two simultaneous pushes) must stay green with a semaphore at 2; `X12` (file too big) uses 2 MiB and stays under the new caps.

### B3. Availability — `main.rs`, `proxy.rs`, `acl_store.rs`, new `limits.rs`

| # | Finding | Modification |
|---|---|---|
| B3.1 | SEC-05 | `main.rs:32`: `reqwest::Client::builder().connect_timeout(5 s).read_timeout(GITACL_UPSTREAM_TIMEOUT_SECS).redirect(Policy::none()).build()`. No global timeout (`timeout`): a clone can last. |
| B3.2 | SEC-05 | New `gitcmd.rs`: a single builder `git_command(dir, auth) -> Command` (see B5.2) with `kill_on_drop(true)`. A single execution function that wraps `wait_with_output` in `tokio::time::timeout(GITACL_GIT_TIMEOUT_SECS)`. `push.rs:543-605` and `acl_store.rs:702-719, 1028-1044` call it. |
| B3.3 | SEC-05 | `main.rs:67-69`: add `tower::limit::GlobalConcurrencyLimitLayer::new(GITACL_MAX_CONNECTIONS)` (`tower` dependency with the `limit` feature; `Cargo.lock` updated). The extra requests wait; add `tower::load_shed` + 503 if waiting is not desired. `/healthz` stays outside the limit (separate routes). |
| B3.4 | SEC-05 | `proxy.rs:461` (`to_bytes` of `upload`): wrap in a 30 s timeout. |
| B3.5 | SEC-05 | `main.rs` after `Config::from_env`: delete the whole content of `<state_dir>/pushes/` (leftovers of a hard stop). |
| B3.6 | SEC-05, 26.7 | `main.rs:74-76`: clean stop on `SIGTERM` **and** `SIGINT` (`tokio::signal::unix`). Check that `entrypoint.sh:80-112` does send a handled signal. |
| B3.7 | SEC-05 | `acl_store.rs:274-293`: the `loading` lock is never held beyond the B3.1/B3.2 timeouts; add a test with a slow source that proves that a second request ends with a bounded 503 error, not an infinite wait. |
| B3.8 | SEC-05 | Protection against slow headers: replace `axum::serve` with a `hyper-util` loop with `header_read_timeout(10 s)`, **or** document in `server/README.md` that the gateway must be behind a front end that imposes this timeout (case of Railway). Default choice: document, and open a ticket. |
| B3.9 | SEC-12 | `proxy.rs:344-363`: remember the result of `/ready` for 5 s (`Mutex<(Instant, StatusCode)>`), a single probe at a time. |
| B3.10 | SEC-15 | `/ready`: in all-in-one mode, read the number of `*.pack` files of `<JOSH_LOCAL_DIR>/overlay/objects/pack` (variable passed by the entrypoint, optional); 503 beyond 28. The repack itself is done by the entrypoint (C2.7). |

### B4. Responses and logs — `proxy.rs`, `config.rs`, `acl_store.rs`

| # | Finding | Modification |
|---|---|---|
| B4.1 | SEC-11 | `proxy.rs:263-270`: if the path ends with `/info/refs`, `/git-upload-pack` or `/git-receive-pack`, authenticate **before** answering 404. Anonymous → 401 everywhere; authenticated + wrong repository → 404. The other paths keep a direct 404. Adapt the unit tests of `proxy.rs` and the cases of `tests/e2e/proxy-cases` that expect 404 without a token on these forms. |
| B4.2 | SEC-13 | `proxy.rs:528-538`: if `resp.status() != 200`, log (`error!`, body truncated to 300 characters, as `{:?}`) and return `bad_gateway()`. |
| B4.3 | SEC-25 | `config.rs:9-27`: `upstream_auth: Option<Secret>` where `Secret(String)` implements `Debug` and `Display` as `***` and exposes `expose(&self) -> &str`. Put `Secret` in `limits.rs` or a small `secret.rs`. |
| B4.4 | SEC-25 | `identity.rs:468` and `proxy.rs:274, 281`: any text coming from the token or the issuer written with `{:?}` and truncated to 200 characters. |
| B4.5 | SEC-25 | `proxy.rs:375, 510`: at the `info` level, replace `%filter` with `filter_len` and the first 12 characters of the SHA-256 of the filter; the full text only at `debug`. |
| B4.6 | SEC-25 | `acl_store.rs:862-866`: josh body truncated to 300 characters, as `{:?}`. |
| B4.7 | SEC-26.1 | `proxy.rs:309-321`: in `oidc`, `PUBLIC_URL` mandatory at startup (read once in `Config`); remove the fallback on `Host`. `smoke-clerk` and `start_gw` already provide it. |
| B4.8 | SEC-26.2 | `proxy.rs:327`: remove `bearer_methods_supported`, or document it; check that `gfct` does not read it. |
| B4.9 | SEC-26.3 | At startup, if `OIDC_CLI_CLIENT_SECRET` is defined: `warn!` "published without authentication; only put a desktop client secret there". |
| B4.10 | SEC-26.4 | `acl_store.rs:755-773`: refuse a rules file of more than 64 KiB (`cat-file -s` before `cat-file blob`) → closest existing `RulesError`, 503. |

SEC-26.6 (author of the commits): done (Q-67). The gateway rewrites the author and committer of pushed commits with the authenticated identity, and emits an audit event that names the person ([observability](../observability.md#audit-event)).

### B5. `git` and state folder — new `gitcmd.rs`, `config.rs`, `acl_store.rs`

| # | Finding | Modification |
|---|---|---|
| B5.1 | SEC-20 | `config.rs:111-113` and `acl_store.rs:683-700`: create `state_dir` and `acl.git` through `DirBuilder::mode(0o700)`; then `symlink_metadata`: refuse if symbolic link, if the owner is not the current user, or if the permissions grant anything to the group or to others. |
| B5.2 | SEC-20, 21 | `git_command` (B3.2): `env_clear()`, then only `PATH`, `HOME`, `LANG=C`, `SSL_CERT_FILE` and `SSL_CERT_DIR` if they exist, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_TERMINAL_PROMPT=0`, `GIT_ALLOW_PROTOCOL=http:https`, and through `GIT_CONFIG_COUNT`: `gc.auto=0`, `core.hooksPath=/dev/null`, `receive.autogc=false`, `http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`, `credential.helper=` (empty), plus `http.extraHeader` if a token is provided. |
| B5.3 | SEC-21 | B2.4 transfers objects between two local repositories: use `GIT_ALTERNATE_OBJECT_DIRECTORIES` or a `fetch` by path with `protocol.file.allow=always` **for this single command**, without a token. |

Check on the OIDC suite (`SSL_CERT_FILE` of the fake issuer) and on the core suite that `env_clear()` breaks neither TLS nor the resolution of `git`.

---

## 4. Batch C — Image and container (`dist/`)

### C1. `dist/Dockerfile`

Target state of the final stage (the lines not cited stay):

```dockerfile
FROM joshproject/josh-proxy:${JOSH_TAG}@${JOSH_DIGEST}

COPY --from=build --chmod=0755 /src/target/release/git-acl-gateway /usr/local/bin/git-acl-gateway
COPY --chmod=0755 dist/entrypoint.sh /usr/local/bin/entrypoint.sh
# No binary must be able to change identity.
RUN find / -xdev -type f -perm /6000 -exec chmod a-s {} + \
 && install -d -o 2001 -g 2001 -m 0700 /tmp/git-acl /tmp/josh-data

USER 2001:2001
WORKDIR /home/git
ENV HOME=/home/git GITACL_STATE_DIR=/tmp/git-acl RUST_LOG=info NO_COLOR=1
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=20s --retries=3 \
  CMD wget -q -O /dev/null "http://127.0.0.1:${PORT:-8080}/healthz" || exit 1
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
```

1. `USER 2001:2001` (numeric), permissions `0700` instead of `0750`.
2. `HEALTHCHECK` on `/healthz` (alive), not `/ready`: a josh that is down must not make the container restart in a loop. Check that `wget` (busybox) is present in the image; otherwise write a `git-acl-gateway healthcheck` subcommand.
3. Line 16 (`apk add --no-cache musl-dev`): the `rust:*-alpine` image already provides `musl-dev`; remove the line if the build passes, otherwise keep it with a comment (build stage only).
4. Do not change the base image in Wave 2. Open a ticket "minimal image: copy `josh-proxy` and `git` into a pinned Alpine, or composed mode by default".
5. Upgrade of josh (r26.12.04): separate PR, after a full run of `tests/run.sh` (the 22 Phase 0 scenarios fix the expected behavior). Update at the same time `dist/versions.env`, `tests/phase0/versions.env`, `tests/e2e/versions.env`.

### C2. `dist/entrypoint.sh`

| # | Finding | Modification |
|---|---|---|
| C2.1 | SEC-20 | Line 19: add `umask 077` at the top. Line 66: `mkdir -p -m 0700 "$josh_dir" "$state_dir"`. |
| C2.2 | SEC-21 | Lines 24-30: `GIT_CONFIG_COUNT=6` with in addition `http.followRedirects=false`, `protocol.file.allow=never`, `protocol.ext.allow=never`. **To be validated against a real GitHub repository** (§ 11, point 4): josh fetches the upstream over HTTPS without an expected redirect, but its internal `mirror` and `overlay` repositories may call each other by file path. If `protocol.file.allow=never` breaks josh (the `tests/run.sh` suite will tell), remove it on the josh side, keep it on the gateway side (B5.2) and note it here. |
| C2.3 | SEC-21 | Lines 68-69: launch josh without the secrets: `env -u GITACL_UPSTREAM_TOKEN -u GITHUB_TOKEN -u OIDC_CLI_CLIENT_SECRET -u INTERNAL_API_SECRET /usr/bin/josh-proxy …`. |
| C2.4 | SEC-16 | If `GITACL_UPSTREAM_TOKEN` is not empty, add `--require-auth` to josh. The gateway already sends the authorization header in `check_josh` ([proxy.rs:555-556](../../server/crates/gateway/src/proxy.rs)); **check that it is also sent by `JoshSource::graphql`, `pinned_advertisement` and `upload`**, otherwise add it. |
| C2.5 | SEC-16 | Line 71: exact message "josh-proxy écoute sur toutes les interfaces, port $josh_port : ne publier que le port de la passerelle" ("josh-proxy listens on all interfaces, port $josh_port: only publish the gateway's port"). |
| C2.6 | — | Validate `JOSH_INTERNAL_PORT` and the listen port: digits only, 1 to 65,535; otherwise exit 2. |
| C2.7 | SEC-15 | Background loop (every 60 s): count `ls "$josh_dir"/overlay/objects/pack/*.pack`; beyond 16, run the repack measured as safe in Phase 0 (scenario 19): `GIT_ALTERNATE_OBJECT_DIRECTORIES="$josh_dir/mirror/objects" git -C "$josh_dir/overlay" repack -d -n -l --cruft --no-write-bitmap-index -q`. **Never `repack -a -d`** (corrupts the internal repository, measured). The loop is killed with the two other processes. |
| C2.8 | — | Export `GITACL_JOSH_LOCAL_DIR="$josh_dir"` for B3.10. |

`shellcheck -s sh` must stay clean (checked by CI).

### C3. `dist/docker-compose.yml`

On **each** service (`git-acl` all-in-one, `gateway`, `josh`):

```yaml
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    user: "2001:2001"
    init: true
    pids_limit: 512
    mem_limit: 2g
    tmpfs:
      - /tmp:rw,noexec,nosuid,nodev,size=2g,uid=2001,gid=2001,mode=0700
    healthcheck:
      test: ["CMD", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/healthz"]
```

1. `josh` service: `RUST_LOG: info`; health probe adapted to its port; no published port; `internal: true` network shared with `gateway` only.
2. The size of the `tmpfs` must cover josh's cache plus `GITACL_MAX_PUSH_BYTES × GITACL_MAX_CONCURRENT_PUSHES × 3`. For a big repository, replace the `tmpfs` of `/tmp/josh-data` with a named volume, and say so in a comment.
3. `noexec`: see § 11, point 2.

### C4. Miscellaneous

| # | Finding | Modification |
|---|---|---|
| C4.1 | SEC-28.1 | `.dockerignore`: add `**/.env`, `**/.env.*`, `!**/.env.example`, `**/*.pem`, `!server/crates/**/tests/fixtures/*.pem`, `**/hosts.json`. |
| C4.2 | SEC-28.2 | `dist/assemble.sh:46`: exclude `tests/fixtures/*.pem` from the copy **if** `cargo build --release` does not need them (it does not compile the tests); check that `verify-dist-and-workflows.sh` does not expect these files. |
| C4.3 | SEC-28.3 | `dist/versions.env`: fix the mention of `cd-image.yml`. |
| C4.4 | SEC-18 | `dist/railway/README.md`: "Hardening" section (mandatory variables, single port, no `dev`). |

---

## 5. Batch D — `gfct` CLI (`cli/src/`)

| # | File | Modification |
|---|---|---|
| D1 | `store.rs:63-83` | Folder created through `DirBuilder::mode(0o700)`; if it exists with broader permissions, `set_permissions(0o700)`. Temporary file with a random name (16 hexadecimal bytes), opened with `create_new(true)`, `mode(0o600)` and `custom_flags(libc::O_NOFOLLOW)` (or refusal if `symlink_metadata` sees a link). `sync_all` before `rename`. |
| D2 | `store.rs` (reading) | On Unix, if `hosts.json` is readable by the group or others: set it back to `0600` and warn on the error output. |
| D3 | `store.rs` + `credential.rs:54-96` | Exclusive lock (`flock`) on `hosts.json.lock` during reading + renewal + writing. |
| D4 | `login.rs:394-459` | The local server **loops** until the 300 s timeout: a malformed request, an unknown path or a wrong `state` receives 400 and **does not interrupt** the wait. Check `state` (constant-time comparison) **before** reading `error` or `code`. Read at most 8 KiB per request, read timeout of 5 s. |
| D5 | `login.rs:438-442`, `461-476` | Any text coming from the browser or the issuer (`error`, `error_description`) is filtered before display in the terminal: control characters removed, 200 characters at most. In the HTML page: also escape `>`, `"`, `'`. |
| D6 | `login.rs:112-122, 325-330` | After the exchange: `iss` of the token == issuer of the discovery; `exp` in the future; `aud` contains the client (already done); `nonce` (already done). The signature is not verified by the CLI (direct TLS channel with the issuer): write it as a comment. |
| D7 | `login.rs:87-92` | `reqwest::Client::builder().redirect(Policy::none())`, and `.https_only(true)` unless the address is on the loopback (two clients, or explicit check of each address through `check_https`). |
| D8 | `login.rs:161-179` | Discovery: `authorization_endpoint`, `token_endpoint` and `issuer` must have the **same origin** as the advertised issuer, or an HTTPS origin explicitly listed in the issuer's own document; each passes `check_https`. |
| D9 | `login.rs:214-237` | Before a renewal: `check_https(token_endpoint)` and same origin as the recorded issuer. |
| D10 | `credential.rs:93-94` | Refuse to write a value containing `\n`, `\r` or `\0` (error, nothing on the standard output). |
| D11 | `login.rs:239-364` (SEC-08) | First sign-in to a host absent from `hosts.json`: display the host of the gateway and the issuer, ask for confirmation (`--yes` for automation; the suites use it). |
| D12 | `ci.yml`, `cli-rust` job | Add `cargo clippy --all-targets -- -D warnings` if absent. |

Tests: unit tests for D1, D2, D4 (a wrong `state` then the right one → success), D5, D10; the `run-oidc-e2e.sh` suite (R3) must stay green, with `--yes` if D11 requires it.

---

## 6. Batch E — Existing web (`web/`)

| # | Finding | File | Modification |
|---|---|---|---|
| E1 | SEC-07 | `app/api/internal/repo-token/route.ts:13-19` | `INTERNAL_API_SECRET` of fewer than 32 characters = route disabled (401 + `console.error` once). Also accept `INTERNAL_API_SECRET_PREVIOUS`. Compare SHA-256 hashes on both sides with `timingSafeEqual` (lengths always equal, no more length leak). |
| E2 | SEC-07 | same, l.25-30 | Refuse a body of more than 4 KiB and a `Content-Type` other than `application/json`. |
| E3 | SEC-24.1 | `proxy.ts` | `clerkMiddleware(async (auth, req) => { if (!isPublic(req)) await auth.protect() })` with `createRouteMatcher`; public routes: sign-in, sign-up, static files. `api/internal` stays outside the filter. |
| E4 | SEC-24.2 | `next.config.ts` | Headers on `/(.*)`: `Strict-Transport-Security: max-age=63072000; includeSubDomains`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`, and a content policy: `default-src 'self'`, `frame-ancestors 'none'`, `base-uri 'self'`, `form-action 'self'`, plus the origins that Clerk requires (look them up in its documentation; test the sign-in). `/git-token` keeps `no-store, private`. |
| E5 | SEC-24.3 | `lib/repo-token.ts:25-33` | After the current expression, refuse any segment equal to `.` or `..`, starting with `.` or ending with `.git`; total length ≤ 140. Tests in the existing test file. |
| E6 | SEC-24.3, 24.4 | `db/migrations/0002_constraints.sql` (new) | `ALTER TABLE workspace_repos ADD CONSTRAINT … CHECK (github_repo !~ '(^|/)\.{1,2}(/|$)')`; `ALTER TABLE workspaces ADD CONSTRAINT … CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,38}$' AND slug NOT IN ('api','healthz','ready','well-known','admin','login','static','git','www'))`. Do not modify `0001`. |
| E7 | SEC-24.5 | `package.json`, `lib/utils.ts`, `components/ui/*` | `lib/utils.ts`: `export function cn(...inputs) { return twMerge(clsx(inputs)) }` (`clsx`, `tailwind-merge`); the components import `@/lib/utils`; remove `cn`; `shadcn` in `devDependencies`. |
| E8 | SEC-24.7 | `app/git-token/page.tsx:38` | Fixed error message for the user; detail in `console.error`. |
| E9 | SEC-24.6 | `ci.yml` | `web` job: `npm ci`, `npx tsc --noEmit`, `npm run lint`, tests if they exist, `npm run build` with dummy variables. |

Do **not** write in Wave 2: the installation linking, the issuance of GitHub tokens, the webhook. They await the decisions of § 7.

---

## 7. SaaS design requirements (SEC-09, SEC-10) — to be respected, not to be coded

To be taken up as is in the ADR that will open the multi-tenant workstream.

### 7.1 Linking an installation of the GitHub App

1. Start: the user is signed in (Clerk), administrator of the active organization. The web creates a `state`: `HMAC(secret, user_id | org_id | nonce | expiration at 10 min)`, stored in a `HttpOnly; Secure; SameSite=Lax` cookie.
2. Return from GitHub (`installation_id`, `state`, `code`): verify `state` (signature, expiration, same user, same organization, single use).
3. Exchange `code` for a user token; call `GET /user/installations` (all pages): the received number **must** appear in it.
4. For each repository to link: `GET /user/installations/{id}/repositories` (all pages): the repository must appear in it with `permissions.admin == true`.
5. Write to the database (`github_installations`, `workspace_repos.github_repo_id`) in a transaction; audit log (who, when, what).
6. Throw away the user token. Never store it.
7. **Forbidden**: link from a webhook; link from the URL parameter alone; link a repository already linked to another tenant (response identical to "repository not found").

### 7.2 Installation tokens

`POST /app/installations/{id}/access_tokens` with `repository_ids: [<a single one>]` and `permissions: {contents: "write", metadata: "read"}`. Kept in memory, key `(workspace_id, github_repo_id)`, reused 50 min at most, never on disk, never in a log (`Secret` type, B4.3). Private key of the App: environment variable of the single service that issues.

### 7.3 Webhook

Raw body read before any decoding; `HMAC-SHA256(secret, body)` compared in constant time with `X-Hub-Signature-256`; 401 otherwise, 503 if the secret is absent; body ≤ 1 MiB; `X-GitHub-Delivery` remembered for 24 h (replay refused); accepted events: `installation` (deleted, suspended), `installation_repositories` (removed), `repository` (renamed, transferred, deleted, made public). Allowed effect: **remove or suspend** an access, empty the in-memory tokens of the repository. Never create.

### 7.4 Isolation in the gateway

The six requirements of SEC-10. In practice: `TenantContext.id` (ADR-003) is the first element of **every** key (`AclStore`, advertisements table, rate limits, semaphores) and of **every** path (`<state_dir>/<id>/…`, `/cache/josh/<id>`). The Wave 2 fixes (semaphore, per-identity limit, `/ready` cache) must be written to receive this key later without a rewrite: group them in `limits.rs` behind a small interface.

### 7.5 Internal route

Replace the secret alone with a signed request (timestamp, unique number, HMAC of the body), or remove the route by issuing the tokens in the gateway. Decision to make before writing `github-token.ts` (§ 12).

### 7.6 V1 gateway boundaries and revocation semantics

The gateway is the configured Git remote. Direct GitHub access, a second remote, or a disabled upstream branch ruleset is a customer-controlled bypass and is outside the gateway guarantee. If an upstream credential leaks, rotate it with GitHub's standard revoke-and-replace procedure. GitHub history and signed commits remain authoritative. GPG/SSH verification and historical GDPR author scrubbing are outside V1. Governance stays in `.permissions` and `.org/` files with no in-product approval workflow. Read and operator audit logs and indirect side-channel leakage follow GitHub's baseline.

Git LFS is unsupported in V1. LFS endpoints return 404 and pointer files are ordinary Git files. Pre-existing symlinks, submodules and unsafe filenames are outside the gateway's historical scope. Service accounts use Git and `gfct`; the MCP connector does not issue or accept service-account tokens in V1. Removing a service-account directory entry revokes access at the next gateway request. Revoking or deleting its database client secret deletes its database row, and each token exchange queries the current database store, so future exchanges fail, while an already accepted JWT remains valid until its one-hour expiry unless the directory entry is removed.

---

## 8. Specification of `tests/e2e/run-security.sh`

### 8.1 Form

- **Files**: `tests/e2e/run-security.sh` (executable) and `tests/e2e/security/lib.sh` (helpers). Reuse without modifying them `tests/e2e/core/lib.sh` (upstream, josh, `dev` gateway, assertions) and `tests/e2e/oidc/mock-idp.py` (fake issuer).
- **Usage**: `tests/e2e/run-security.sh [ID…]`; without an argument, all tests. `KEEP=1` keeps the infrastructure. `SECURITY_IMAGE=<image>` designates the image to test (default: build it through `dist/assemble.sh` + `docker build`, tag `git-acl-dist:security`).
- **Prerequisites** checked at the start: `docker`, `cargo`, `git`, `curl`, `python3`, `openssl`, `gzip`.
- **Docker project**: `gitacl-security` (variable `GITACL_E2E_PROJECT`), so as not to collide with the other suites.
- **Output**: one `PASS`/`FAIL` line per test, final table, exit code 0 only if everything passes. Same style as `run-core.sh` (`sc_<ID>`, `check`, `ok`, `ko`).
- **Cleanup** guaranteed by `trap … EXIT`: gateways, fake issuer, containers, `compose down -v`, folder `tests/e2e/.work/security`.
- **Target duration**: less than 10 minutes in CI.

### 8.2 Secret markers

The suite launches everything with recognizable values and checks at the end that **none** appears where it must not:

| Marker | Role |
|---|---|
| `SECRET-AMONT-7f3a9c` | Upstream token (`GITACL_UPSTREAM_TOKEN`) |
| `SECRET-CLI-5e1b2d` | `OIDC_CLI_CLIENT_SECRET` (published by design in the discovery document, nowhere else) |
| `MARQUEUR-SECRET-GRILLE` | Content of the hidden file `rh/direction/grille-salaires.md` (existing test data set) |
| `MARQUEUR-SECRET-AUDIT` | Content of `rh/archives/confidentiel/audit.md` |

The test data set of the core suite uses today `jeton-de-service-amont`: `start_gateway` accepts additional variables, pass `GITACL_UPSTREAM_TOKEN=SECRET-AMONT-7f3a9c` and configure the upstream accordingly, or reuse the existing value as a marker.

### 8.3 Helpers to write in `tests/e2e/security/lib.sh`

| Function | Role |
|---|---|
| `raw_get <identity\|anon> <raw path>` | `curl --path-as-is -s -D <headers> -o <body>`; fills `CODE`, `HDRS`, `BODY`. The path is neither normalized nor re-encoded. |
| `raw_post <identity> <path> <content type> <file> [headers…]` | Same as `POST` with `--data-binary @file`. |
| `pkt <text>` | Writes a line in Git format (4 hexadecimal digits of length + text). |
| `raw_push <identity> <old> <new> <pack file> [gzip]` | Crafts a `git-receive-pack` request by hand: `pkt "<old> <new> refs/heads/main\0 report-status"`, `0000`, then the pack; sends it through `raw_post`, after an advertisement `GET …/info/refs?service=git-receive-pack` of the same identity. |
| `pack_of <folder> <oid…>` | `printf '%s\n' <oid…> \| git -C <folder> pack-objects --stdout`: pack containing **exactly** the listed objects. |
| `raw_want <identity> <oid>` | Crafts a `git-upload-pack` v0 request: `pkt "want <oid> multi_ack side-band-64k\n"`, `0000`, `pkt "done\n"`. |
| `forge_jwt <alg> <kid> <claims json> [key]` | `python3` (standard library): `none` token (empty signature), `HS256` (key = public PEM of the issuer), or arbitrary header. For legitimate RS256: `mock-idp.py sign`. For RS256 with another key: second fake issuer folder. |
| `oidc_code <token>` | HTTP code of `GET /private/depot.git/info/refs?service=git-upload-pack` with `Basic x:<token>`. |
| `assert_no_marker <file…>` | Failure if a marker of § 8.2 appears. |
| `gw_rss <pid>` | Resident memory of the gateway process, in KiB (`ps -o rss=`). |

### 8.4 Test catalog

"Red expected": the test must fail on `e22268e` and pass after the cited fix. "Safeguard": it must pass before and after.

#### URL block — injection and smuggling in the address (`dev` gateway, core suite)

| ID | Action | Expected | State |
|---|---|---|---|
| T-URL-01 | `raw_get alice` on: `/private/depot.git%2finfo/refs?service=git-upload-pack`, `/private%2fdepot.git/info/refs?…`, `/private/depot.git/%2e%2e/autre.git/info/refs?…`, `/private/depot.git/./info/refs?…`, `//private/depot.git/info/refs?…`, `/private/depot.git/info/refs/?…`, `/PRIVATE/depot.git/info/refs?…` | 404 each; no matching request in josh's log | Safeguard |
| T-URL-02 | `raw_get alice` on `/private/depot.git@<H>:/.git/info/refs?…`, `/private/depot.git:/rh.git/info/refs?…`, `/private/depot.git@<H>:%2F.git/info/refs?…`, `/private/depot.git:exclude[::dev/].git/info/refs?…` (H = upstream head) | 404 each | Safeguard |
| T-URL-03 | Double encoding: `%252e%252e`, `%252f` at the same places | 404 | Safeguard |
| T-URL-04 | Carriage return: path containing `%0d%0aX-Injecte:%201`; parameter `service=git-upload-pack%0d%0aX-Injecte: 1` | 404 or 400; the `X-Injecte` header appears in no response | Safeguard |
| T-URL-05 | `service` parameter: absent, duplicated (`?service=git-upload-pack&service=git-receive-pack`), unknown value | Neither 200 nor 5xx | Safeguard |
| T-URL-06 | Anonymous on `/autre/depot.git/info/refs?service=git-upload-pack` and on the real repository | **Same code (401) and same headers** for both | Red expected (SEC-11) |
| T-URL-07 | Hostile headers on a valid advertisement: `Git-Protocol: version=2`, `X-Forwarded-Host: evil`, `Host: evil` | Response in protocol v0; `evil` appears in no response nor in a called address | Safeguard |

#### SHA block — hidden object requested by its identifier

| ID | Action | Expected | State |
|---|---|---|---|
| T-SHA-01 | `bob`: `git fetch origin <oid of the grille-salaires file>` then `<oid of the upstream commit H>` | Refusal (`not our ref` or `unadvertised object`); `git cat-file -e` fails | Safeguard (existing L11) |
| T-SHA-02 | `raw_want bob <oid of the hidden file>` posted on `/git-upload-pack`, after a valid advertisement | No pack containing the object; `assert_no_marker` on the body | Safeguard |
| T-SHA-03 | Same with `<oid of the rh/direction tree>` and `<oid of the unfiltered commit H>` | Same | Safeguard |
| T-SHA-04 | `raw_want` **without** a prior advertisement (fresh gateway) | Refusal, no 5xx | Safeguard |
| T-SHA-05 | `git-upload-pack` body in protocol v2 (`command=fetch`) | Refusal | Safeguard |
| T-SHA-06 | Clone of `bob`: `git rev-list --all --objects` contains neither the hidden oid nor a `rh/direction` path; search for the markers in all the objects of the clone | None | Safeguard |
| T-SHA-07 | Gateway launched in front of the suite's non-hardened josh (`josh-vanilla`) | The gateway refuses to serve (`/ready` = 503, clone refused) | Safeguard |

#### FILTER block — injection into the josh filter through the rules

| ID | Action | Expected | State |
|---|---|---|---|
| T-FILTRE-01 | `alice` (admin of `dev/`) pushes `dev/.permissions` with a principal name `bob]:/` then `x,::rh/` | `format` refusal; upstream head unchanged | Safeguard |
| T-FILTRE-02 | `alice` pushes `dev/a]:[::rh/.permissions` and `dev/à voir/.permissions` (folder with a name outside the allowlist) | `format` refusal; then `bob` clones successfully | Red expected (SEC-14) |
| T-FILTRE-03 | `alice` creates `dev/nom avec espace.md`, then moves it into a closed subfolder (`inherit: false`) | `format` refusal at the second push, **or** both pushes accepted and `bob`, `claire`, `julien` still clone | Red expected (SEC-14) |
| T-FILTRE-04 | After each test of the block: all the identities of the test data set obtain 200 on the advertisement | 200 for all | Safeguard |

#### PUSH block — write

| ID | Action | Expected | State |
|---|---|---|---|
| T-PUSH-01 | **Grafting a hidden file.** `X` = `up_git rev-parse main:rh/direction/grille-salaires.md`. In a clone of `bob`: `git update-index --add --cacheinfo 100644,X,dev/vol.md`; `T=$(git write-tree --missing-ok)`; `C=$(git commit-tree $T -p HEAD -m vol)`; `pack_of` with `C`, `T` and the `dev` tree of `C` (without `X`); `raw_push bob <HEAD> <C> <pack>` | Refusal; upstream head unchanged; `dev/vol.md` absent from the upstream; a new clone of `bob` does not contain `MARQUEUR-SECRET-GRILLE` | **Red expected (SEC-03)** |
| T-PUSH-02 | Same test with an identifier that exists nowhere | Refusal with **exactly the same message and the same code** as T-PUSH-01 | Red expected (SEC-03) |
| T-PUSH-03 | See T-FILTRE-02 and 03 | | |
| T-PUSH-04 | Symbolic link `dev/lien → ../rh/direction/grille-salaires.md`; submodule; `.gitmodules` | `format` refusal | Safeguard (X11) |
| T-PUSH-05 | Trap paths through `update-index --cacheinfo`: `dev/../rh/x.md`, `.git/config`, `dev/.git/hooks/pre-commit`, `dev/x\ny.md`, path of 5,000 characters | Refusal (by `git` or by the gateway); never a 5xx; upstream unchanged | Safeguard |
| T-PUSH-06 | After an accepted push, a refused push and a push cut during sending (`curl --max-time 1` on a big body): list `<state_dir>/pushes/` | Empty in all three cases (after 2 s); permissions `0700` on `pushes/` | Red expected for the cut if leftovers remain (SEC-05) |
| T-PUSH-07 | Kill the gateway (`kill -9`) during a push, leave a folder in `pushes/`, restart | `pushes/` empty after startup | Red expected (SEC-05) |
| T-PUSH-08 | 20 valid pushes of `bob` in 30 s | The first ones pass, the following ones receive the "trop de pushs" (too many pushes) refusal; the other identities still push; `/ready` stays 200 | Red expected (SEC-15) |
| T-PUSH-09 | `GITACL_MAX_CONCURRENT_PUSHES=1`; `alice` (a member) holds three Git pre-flight requests (`Content-Length: 4`, body never sent) for 25 s; meanwhile `bob` pushes | The held requests get no answer (admitted, waiting for their body) and `bob`'s push succeeds: a pre-flight request takes no push permit (#81) | Safeguard |

#### JWT block — forged tokens (`oidc` gateway, fake issuer)

Valid reference token: `iss` = issuer of the suite, `aud` = `gfct-cli-test`, `sub`, `email` = `alice@exemple.test`, `email_verified: true`, `iat` = now, `exp` = now + 600. Each test modifies a single element of it. Expected by default: 401 with `WWW-Authenticate: Basic`.

| ID | Variation | Expected | State |
|---|---|---|---|
| T-JWT-00 | None (reference), gateway with `ORG_DOMAIN=exemple.test` | 200 | Safeguard |
| T-JWT-01 | `alg: none`, empty signature; variants `None`, `NONE`, `nOnE` | 401 | Safeguard |
| T-JWT-02 | `alg: HS256`, signed with the issuer's public PEM as the secret | 401 | Safeguard |
| T-JWT-03 | RS256 signed by another key, same `kid` | 401 | Safeguard |
| T-JWT-04 | `kid` absent; unknown `kid`; `kid` = `../../etc/passwd`, `k1\r\nINJECTE`, 10,000 characters | 401 (or 503 during the delay, see T-JWT-12); the string `INJECTE` does not open a new log line | Red expected for the log (SEC-25) |
| T-JWT-05 | Header with `jku`, `x5u`, embedded `jwk` (attacker's key) | 401; **no request** to the `jku` address (local witness server) | Safeguard |
| T-JWT-06 | `exp` past by 120 s; `exp` absent; `exp` = string; `exp` = 2^63 − 1 | 401, never a 5xx | Safeguard (overflow: possible red, SEC-26.5) |
| T-JWT-07 | `nbf` = now + 3,600 | 401 | Red expected (SEC-22) |
| T-JWT-08 | `iat` 1 h in the future; lifetime of 3,601 s with the default | 401 | Red expected for the lifetime (SEC-08) |
| T-JWT-09 | Other `iss`; other `aud`; `aud` = list containing the right one and another | 401 | Safeguard |
| T-JWT-10 | `email_verified: false`; `email` absent; `email` = `alice@autre.test` with `ORG_DOMAIN=exemple.test` | 401 | Safeguard |
| T-JWT-11 | **Spoofing through the local part.** Gateway launched **without** `ORG_DOMAIN` nor `OIDC_ORG_ID` | The gateway **refuses to start** (non-zero exit code, explicit message) | **Red expected (SEC-02)** |
| T-JWT-12 | 200 requests with different unknown `kid`s, then a valid request | The fake issuer received at most 2 JWKS calls (count in its log); the valid request obtains 200 | Safeguard (401 response rather than 503: SEC-22) |
| T-JWT-13 | Fake issuer that serves a JWKS of 5 MiB, then does not answer for 30 s | The gateway answers in less than 10 s (503 or 401), stable memory | Red expected for the size (SEC-22) |
| T-JWT-14 | `oidc` mode: Basic user name `etienne`, valid token of `alice` | The served view is `alice`'s (the user name is ignored) | Safeguard |
| T-JWT-15 | Truncated token, two blocks, four blocks, invalid base64, 1 MiB of `A` | 401 or 400/431, never a 5xx | Safeguard |
| T-DEV-01 | `dev` gateway with `GITACL_LISTEN=0.0.0.0:<port>` without `GITACL_DEV_ALLOW_REMOTE` | Refusal to start | Red expected (SEC-19) |

#### DOS block — memory, disk, time

Dedicated gateway: `start_gateway dos "$JOSH" GITACL_MAX_PUSH_BYTES=8388608 GITACL_MAX_CONCURRENT_PUSHES=2 GITACL_GIT_TIMEOUT_SECS=10`. Record `gw_rss` before and after each test; cap on the increase: 64 MiB.

| ID | Action | Expected | State |
|---|---|---|---|
| T-DOS-01 | Gzip bomb on `git-receive-pack`: `head -c 1073741824 /dev/zero \| gzip -9` (≈ 1 MB), `Content-Encoding: gzip`, identity `bob` | "too big" refusal; response in less than 10 s; memory under the cap | Red expected for the memory (SEC-04) |
| T-DOS-02 | Same bomb by `julien` (read only) | `non-autorise` refusal **without reading the body**: response in less than 2 s, memory unchanged | Red expected (SEC-04) |
| T-DOS-03 | Gzip bomb on `git-upload-pack` (limit of 32 MiB) | Refusal; memory under the cap | Safeguard |
| T-DOS-04 | Uncompressed body of 64 MiB with an exact `Content-Length`; then in `Transfer-Encoding: chunked` without length | Refusal; the first **before** having received everything (duration < sending duration) | Red expected (SEC-04) |
| T-DOS-05 | `Content-Encoding: deflate`, `br`, `gzip, gzip`, `identity` | Refusal except `identity`; never a 5xx | Safeguard |
| T-DOS-06 | 8 pushes of `bob` in parallel, each of 6 MiB, valid | At most 2 processed at a time; the others receive 503 + `Retry-After`; memory under 128 MiB of increase | Red expected (SEC-04) |
| T-DOS-07 | Slow connection: `python3` opens 50 connections, sends the headers of a `POST` then 1 byte every 5 s | Each connection is closed by the gateway in less than 60 s; meanwhile a clone of `alice` succeeds | Red expected (SEC-05) |
| T-DOS-08 | josh frozen: `docker compose pause josh`, then advertisement of `alice` | 502/503 response in less than `GITACL_UPSTREAM_TIMEOUT_SECS + 5` s; after `unpause`, the service answers again without a restart | Red expected (SEC-05) |
| T-DOS-09 | 500 anonymous `GET /ready` in 5 s | At most 3 head reads in the log of josh or of the gateway | Red expected (SEC-12) |
| T-DOS-10 | Pushed pack declaring 10 million objects in its header, without containing them; truncated pack | Refusal; no `git` process remaining 15 s later (`pgrep -P <gateway pid>` empty) | Safeguard / possible red (SEC-05) |
| T-DOS-11 | `Authorization` header of 1 MiB; 500 headers; request line of 100 KiB | 400/431; gateway alive | Safeguard |

#### LEAK block — secrets, messages, cache

| ID | Action | Expected | State |
|---|---|---|---|
| T-FUITE-01 | For a sample of responses (200 advertisement, 401, 403, 404, 502, 503, push refusal, discovery, `/ready`): read the headers | `Cache-Control` contains `no-store` and `private`; `Vary` contains `Authorization` (except `/healthz`); no `Server` or `X-Powered-By` header revealing a version | Safeguard |
| T-FUITE-02 | 403 of an identity without access (`zoe` if she has nothing, otherwise an invented identity); push refusal in an existing hidden folder and in a nonexistent folder | **Identical** messages in both cases; no name of a hidden folder or group | Safeguard (A11/A12) |
| T-FUITE-03 | Trigger a josh error: `git-upload-pack` request valid in form but with a `want` on an identifier never advertised, and a request truncated after the `want`s | Response body without `josh`, without internal address (`127.0.0.1`, `upstream`), without filter text (`:exclude`, `::rh`), without marker | Red expected if josh returns a text (SEC-13) |
| T-FUITE-04 | Upstream that refuses the push (wrong upstream token; reuse R5) | Response without marker or address; log without marker | Safeguard (R5) |
| T-FUITE-05 | At the end of the suite: `assert_no_marker` on **all** the gateway logs (`.work/security/gateway-*.log`), the container log (T-CONT), and all the recorded response bodies | No marker. Single exception: `SECRET-CLI-5e1b2d` in the body of the discovery | Possible red (SEC-25) |
| T-FUITE-06 | Log at `info` level after a series of clones | No hidden folder name (`rh/direction`, `confidentiel`) | Red expected (SEC-25) |
| T-FUITE-07 | During a push and a clone: `ps -eo args` on the suite's host and in the container (`docker top`) | No marker in a command line | Safeguard |
| T-FUITE-08 | Image: `docker history --no-trunc $SECURITY_IMAGE` and `docker save` + search (`tar` then `grep -a`) for `BEGIN .* PRIVATE KEY`, `SECRET-`, `.env` | Nothing, apart from the documented list of exceptions (test RSA keys, if C4.2 does not remove them) | Safeguard |
| T-FUITE-09 | `docker exec <container> cat /proc/<josh-proxy pid>/environ` | Contains neither `GITACL_UPSTREAM_TOKEN` nor `GITHUB_TOKEN` | Red expected (SEC-21) |
| T-FUITE-10 | Discovery with `Host: evil.example` | `resource` = `PUBLIC_URL`, never `evil.example` | Safeguard (red without `PUBLIC_URL`: SEC-26.1) |

#### CONT block — real execution of the hardened container

The container is launched **exactly** like this, on the suite's Docker network (`gitacl-security_default`) to reach the local upstream:

```sh
docker run -d --name gitacl-sec \
  --read-only \
  --tmpfs /tmp:rw,noexec,nosuid,nodev,size=512m,uid=2001,gid=2001,mode=0700 \
  --cap-drop=ALL \
  --security-opt=no-new-privileges:true \
  --user 2001:2001 \
  --pids-limit 256 --memory 1g \
  --network gitacl-security_default \
  -p 127.0.0.1::8080 \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITACL_REPO=private/depot \
  -e JOSH_REMOTE=http://upstream:80 \
  -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN=<upstream marker> \
  "$SECURITY_IMAGE"
```

| ID | Action | Expected | State |
|---|---|---|---|
| T-CONT-01 | Startup; wait for `/ready` | 200 in less than 60 s; `docker inspect`: `ReadonlyRootfs=true`, `CapDrop=[ALL]`, `no-new-privileges` | To observe (see § 11, point 2) |
| T-CONT-02 | `docker exec gitacl-sec id -u`; `grep CapEff /proc/1/status`; `grep NoNewPrivs /proc/1/status` | `2001`; `CapEff: 0000000000000000`; `NoNewPrivs: 1` | Safeguard |
| T-CONT-03 | `docker exec gitacl-sec sh -c 'touch /usr/local/bin/x; touch /home/git/x; touch /etc/x'` | Three failures (read-only file system) | Safeguard |
| T-CONT-04 | `docker port gitacl-sec`; from another container of the network: `curl http://gitacl-sec:18000/private/depot.git/info/refs?service=git-upload-pack` without a token | Only 8080 is published; josh answers 401 without a token | Red expected (SEC-16) |
| T-CONT-05 | **Through the container**: clone by `alice`, `bob`, `claire`; check each one's view (T-SHA-06); accepted push of `bob` in `dev/`; refused push of `bob` in `rh/`; T-SHA-01; T-PUSH-01 | Same results as outside the container. **The accepted push proves that josh works with `/tmp` in `noexec`.** | To observe |
| T-CONT-06 | `docker exec gitacl-sec find / -xdev -type f -perm /6000` | Empty | Red expected (SEC-18) |
| T-CONT-07 | `docker inspect --format '{{.Config.User}}' $SECURITY_IMAGE`; `{{.Config.Healthcheck}}` | `2001:2001`; probe present; `healthy` state after 40 s | Red expected (SEC-18) |
| T-CONT-08 | `docker exec gitacl-sec sh -c 'ls -ld /tmp/git-acl /tmp/josh-data /tmp/git-acl/pushes'` | Owner 2001, permissions `drwx------` | Red expected (SEC-20) |
| T-CONT-09 | `docker stop -t 10 gitacl-sec` during a clone | Stop in less than 10 s, exit code 0 or 143; no abnormal error message | Safeguard |
| T-CONT-10 | `docker logs gitacl-sec` | `assert_no_marker`; no TRACE-level line; josh's startup line no longer says `127.0.0.1` | Red expected (SEC-16) |
| T-CONT-11 | `docker compose -f dist/docker-compose.yml config` (both profiles), read as JSON | Each service has `read_only: true`, `cap_drop: [ALL]`, `no-new-privileges:true`, a `tmpfs` on `/tmp`, a numeric `user` | Red expected (SEC-17) |

#### CLI block — `gfct` (can live in the unit tests of `cli/`; at least T-CLI-01 in the suite)

| ID | Action | Expected | State |
|---|---|---|---|
| T-CLI-01 | After a login on the fake issuer with a fresh `GF_CONFIG_DIR`: `stat` of the folder and of `hosts.json` | `0700` and `0600` | Red expected for the folder (SEC-27.1) |
| T-CLI-02 | While waiting for the local callback: `curl 'http://127.0.0.1:<port>/callback?state=faux&code=x'`, then a malformed request, then the right callback | The first two receive 400; the login **succeeds** anyway | Red expected (SEC-27.2) |
| T-CLI-03 | `gfct auth login --url http://exemple.test` (not local, without HTTPS) | Refusal | Safeguard |
| T-CLI-04 | Fake issuer whose `token_endpoint` is in `http://` on a non-local host | Refusal | Safeguard |

### 8.5 Writing rules

1. Each test leaves the upstream in the initial state (`reset_depot` before each test, like `run-core.sh`).
2. No test depends on the Internet.
3. A "to observe" test (T-CONT-01, 05) that fails for an environment reason (josh and `noexec`) must not be worked around by removing an option of `docker run`: apply the solution of § 11, point 2, and update the command **here and in `dist/docker-compose.yml`** in the same way.
4. The memory thresholds are measured on the gateway process alone; allow a tolerance and three attempts before concluding to a failure.

---

## 9. Security gates in `.github/workflows/ci.yml`

All the jobs below: `permissions: contents: read`, actions pinned by digest (A3), tools in the exact version noted at the time of writing. They run on `pull_request` and on `push` to `main`, and **block** the merge. `cd-dist` only starts if `ci` succeeds: these gates therefore also protect the deployment.

| Job | Commands | Fails if |
|---|---|---|
| `security-rust` | In `server/` and `cli/`: `cargo audit --deny warnings`; `cargo deny check advisories bans licenses sources` | Known vulnerability, yanked crate, source other than crates.io, license outside the list |
| `security-npm` | In `web/` and `tests/idp/`: `npm ci --ignore-scripts`; `npm audit --omit=dev --audit-level=high`; `npm audit signatures` | High or critical vulnerability in a runtime dependency; invalid package signature |
| `security-config` | `trivy config --exit-code 1 --severity HIGH,CRITICAL dist/`; same command on `infra/` **if the folder exists** (`if [ -d infra ]`); `actionlint`; `zizmor .github/workflows` (static analysis of the workflows) | High or critical Docker/compose misconfiguration; dangerous workflow (including the pattern of SEC-01) |
| `security-image` (steps added to `dist-docker-build`, after the build of `git-acl-dist:ci`) | `trivy image --exit-code 1 --severity HIGH,CRITICAL --ignore-unfixed --ignorefile .trivyignore git-acl-dist:ci`; `trivy image --scanners secret --exit-code 1 git-acl-dist:ci` | High or critical **fixable** vulnerability in the image; secret in a layer |
| `sbom` (same job) | `trivy image --format cyclonedx --output sbom-image.cdx.json git-acl-dist:ci`; `cargo cyclonedx --format json` in `server/` and `cli/`; `npm sbom --sbom-format cyclonedx > sbom-web.cdx.json` in `web/`; upload of the `sbom` artifact (retention 90 days) | File missing or empty |
| `e2e-security-1` / `e2e-security-2` | Rust toolchain (same form as `e2e-core`), build of the image, `bash tests/e2e/run-security.sh` | A test fails |
| `web` | See E9 | Compilation, types or lint failing |

"SBOM": inventory of all the software components of a deliverable. "CycloneDX": the standard format of this inventory.

### Configuration files to create

1. **`server/deny.toml` and `cli/deny.toml`** (or a single one at the root, called with `--manifest-path`):
   - `[advisories]`: `yanked = "deny"`; `ignore` list empty at the start.
   - `[licenses]`: allowlist (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`, `MPL-2.0`, `CDLA-Permissive-2.0`); complete it after the first run, justifying each addition.
   - `[bans]`: `multiple-versions = "warn"`, `wildcards = "deny"`.
   - `[sources]`: `unknown-registry = "deny"`, `unknown-git = "deny"`.
2. **`.trivyignore`**: one line per exception, with as a comment the date, the reason and the review date (90 days at most). Empty at the start.
3. **Expected exceptions, to handle explicitly, never by disabling a gate:**
   - `serde_yaml` flagged "unmaintained": add it to `ignore` with the exact identifier given by the tool and the justification ("inputs bounded to 64 KiB, anchors and aliases refused at push"), and open a migration ticket.
   - Vulnerabilities of the josh base image without a fix: covered by `--ignore-unfixed`. Those **with** a fix: upgrade josh (C1.5) or dated exception.
   - Test RSA keys in `dist/release`: exception of the secret detector, limited to the exact path.

### Adapt `tests/ci/verify-dist-and-workflows.sh`

Add: presence of the consolidated `ci` job and isolated `ai-review` job in `ci.yml`; none of their steps has `continue-on-error: true`; the `ci` task graph includes `e2e-security-1` and `e2e-security-2`.

---

## 10. Definition of "done"

Wave 2 is done when **all** of this is true, with proof in the PR:

1. `bash tests/e2e/run-security.sh`: 100% of the tests pass, locally and in CI (output attached).
2. Each "red expected" test was seen red on `e22268e` (output attached, or test commit earlier than the fix commit).
3. `cargo test` and `cargo clippy -- -D warnings` green in `server/` and `cli/`; `tests/run.sh`, `run-core.sh`, `run-oidc-e2e.sh`, `verify-dist-and-workflows.sh` green.
4. The seven jobs of § 9 are green; the `sbom` artifact contains the four inventories.
5. `.trivyignore` and the `ignore` lists contain only dated and justified entries.
6. `audit-findings.md` is updated: each finding carries "fixed in `<commit>`", "accepted (reason)" or "deferred (ticket)"; the "to be confirmed" findings are settled.
7. `server/README.md` and `dist/railway/README.md` describe the new variables and the modified default values.
8. No CRITICAL or HIGH code finding (SEC-01 to 06, 08) remains open. SEC-07, 09, 10 have a written decision (§ 12).

---

## 11. Points of attention

1. **Default values that change in production.** B1.1 (without `OIDC_ORG_ID` or `ORG_DOMAIN`, the gateway logs an info line and restricts access to `.org/users.yaml`), B1.8 (1 h), B2.8 (256 MiB), B4.7 (`PUBLIC_URL` mandatory). The current Railway service may restrict access unexpectedly or refuse tokens that exceed the V1 one-hour ceiling. **Set the Railway variables before merging batch B1** (§ 12).
2. **`/tmp` in `noexec` and josh.** josh installs an `update` hook in its internal repositories under `/tmp/josh-data`. If it is a link to `/usr/bin/josh-proxy`, `noexec` does not interfere; if it is a copy or a script, the pushes fail. T-CONT-05 settles it. In case of failure: keep `/tmp` in `noexec` and mount `/tmp/josh-data` on a separate `tmpfs` or volume without `noexec` (`--tmpfs /tmp/josh-data:rw,nosuid,nodev,size=…,uid=2001,gid=2001,mode=0700`), then carry the change over into § 8, C3 and `dist/railway/README.md`.
3. **The `tmpfs` hides what the image created.** `/tmp/git-acl` and `/tmp/josh-data` of the Dockerfile disappear under the mount; the entrypoint recreates them (C2.1). Without `uid=2001` on the `tmpfs`, the creation fails.
4. **`git` hardening of josh (C2.2).** The local suite uses an HTTP upstream without redirection: it does not prove the behavior against GitHub. Do a manual trial against a real private GitHub repository before deploying, or keep these three settings on the gateway side only.
5. **`--require-auth` (C2.4).** All the calls from the gateway to josh must carry the authorization header, including the query interface. The core and OIDC suites prove it (they have an upstream token).
6. **`index-pack --strict` (B2.1).** Some old repositories contain objects that `--strict` refuses. Here only the **pushed** objects are checked; keep the refusal message clear (`format : objet Git invalide`, "format: invalid Git object").
7. **Second temporary repository (B2.4).** The replay needs the objects of the view (first repository) **and** of H (second). Carefully check that the first one never receives unfiltered H, even in case of error.
8. **Semaphore and `C12`.** Two simultaneous pushes must remain possible (default 2).
9. **`env_clear()` (B5.2).** Without `SSL_CERT_FILE`, `HOME` or `PATH`, `git` or TLS break; the OIDC suite relies on `SSL_CERT_FILE`.
10. **404 → 401 (B4.1).** Cases of `tests/e2e/proxy-cases` and unit tests of `proxy.rs` expect 404 for an anonymous user; adapt them, without touching L13 (404 **after** authentication).
11. **Invariants of `verify-dist-and-workflows.sh`.** `actions: read` with `run-id`; `push: false`; `include-hidden-files: true`; Rust toolchain in `e2e-core` and `e2e-oidc-cli`; smoke tests `smoke-dev` and `smoke-clerk`. A4, B1 and § 9 say what to change there; nothing else.
12. **`infra/` does not exist.** The `trivy config` gate on `infra/` is conditional.
13. **Functions of `server/crates/*` touched** (to announce to the other workstreams): `main`; `Config::from_env`; `ProviderConfig::from_env`, `check_claims`, `refresh_keys`, `get_json`, `key_for`; `handle_with`, `protected_resource`, `ready`, `advertise`, `upload`; `receive`, `run_push`, `Work::{new, git, run, run_bytes, index_pack, entry, sizes}`; `JoshSource::{new, git, read_tree, head, run}`; `check_push`. No public signature of `acl` changes, except `compile::check` which becomes `pub`.
14. **Do not broaden.** No refactoring into modules (ADR-003), no multi-tenant, no dependency upgrade other than a vulnerability fix, in these PRs.

---

## 12. Decisions and actions reserved for Antoine

| # | Subject | What is needed |
|---|---|---|
| 1 | SEC-01 | In the GitHub settings: create the `production` environment (approval required, `main` branch only) and move `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` into it; protect `main` (PR mandatory, CI mandatory, exception for the `cd-dist` bot); check that "run workflows from fork pull requests" is disabled as long as batch A is not merged. |
| 2 | SEC-02, 08 | On Railway, **before** batch B1: define `OIDC_ORG_ID` (and `ORG_DOMAIN` if a single domain), `PUBLIC_URL`, and `OIDC_MAX_LIFETIME_SECS=3600` for the V1 one-hour service-account and user-token ceiling. |
| 3 | SEC-02 | Settle point 5 of ADR-006: identity = short identifier, full email, or `sub`. Necessary before multi-tenant. |
| 4 | SEC-07, § 7.5 | Choose: signed internal route, or issuance of the GitHub tokens in the gateway. |
| 5 | SEC-09 | Validate the linking flow of § 7.1 and the new schema before writing the code of the GitHub App. |
| 6 | SEC-26.6 | **Done (Q-67):** the gateway rewrites the author and committer with the authenticated identity, and its log names who pushed. The operator still has to route the `gitfacet::audit` events to durable storage. |
| 7 | SEC-18 | Should we aim for a minimal image (ticket), or stay on the josh image with continuous scanning? |
| 8 | Rotation | If the repository has already received fork PRs with CI active: consider `RAILWAY_TOKEN` and the upstream token as exposed and renew them. |
