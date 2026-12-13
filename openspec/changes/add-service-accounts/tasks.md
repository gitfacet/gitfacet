# Tasks

## 1. Gateway

- [x] 1.1 Parse `.org/identities.yaml` (version 3) with `type`, `owner`; keep reading `.org/users.yaml`; refuse both at once; verify with `cargo test -p acl`
- [x] 1.2 Push rules: directory rename accepted, service accounts never admin, `.org/agents.yaml` refused; verify with push policy tests
- [x] 1.3 Resolution: `@all` excludes service accounts, service accounts capped at `write`; machine identities match only service entries
- [x] 1.4 `oidc` provider: accept Clerk M2M JWTs (`mch_…`) with issuer, expiry and lifetime checks; verify with identity-oidc tests

## 2. Web

- [x] 2.1 Read the directory from either file; `@all` built-in in the explorer
- [x] 2.2 Directory edits with comments kept and in-commit rename; verify with `lib/identities.test.ts`
- [x] 2.3 Routes: change identities (super-admin of the head), mint tokens (owner or super-admin); a caller without rights gets nothing
- [x] 2.4 Team settings: identities card per repository, add person, add service account, remove, create token
- [x] 2.5 Persist machine ownership per workspace and repository; use read-only GitHub tokens for token minting

## 3. Rollout

- [ ] 3.1 Enable machines on the Clerk instances (staging, production)
- [ ] 3.2 Deploy the gateway before the web app, so renamed directories are readable
- [ ] 3.3 Rename `.org/users.yaml` in `etdej/git-acl-demo` and in the E2E seeds
- [ ] 3.4 Mint a real M2M JWT on staging and clone through the gateway with it
