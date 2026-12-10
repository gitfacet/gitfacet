## 1. Split (#22)

- [x] 1.1 `gitacl-core`: types, interfaces, `AclStore`, `gitcmd`, `secret`, `maintenance`
- [x] 1.2 Six modules in `server/modules/`, `git-acl-gateway` binary with Cargo features
- [x] 1.3 `dist/assemble.sh` copies `server/modules`; test suites in `UPSTREAM_BACKEND=local-git`

## 2. Pack maintenance (#16)

- [x] 2.1 `PackMaintenance` (thresholds 20 and 28, exclusion of pushes, 120 s timeout)
- [x] 2.2 `StaticJosh` and `GITACL_JOSH_DIR`; shell loop removed from `dist/entrypoint.sh`
- [x] 2.3 `tests/e2e/run-endurance.sh` and `e2e-endurance` job

## 3. Upstream refusal (#23)

- [x] 3.1 `classify_upstream_failure` and fixed explanations
- [x] 3.2 R5 checks the absence of `pull --rebase`

## 4. Catalog (#17)

- [x] 4.1 `tests/e2e/SCENARIOS.md` and comment in `core/lib.sh`
- [x] 4.2 Fixture moved to `server/crates/acl/tests/fixtures/company-repo/`
