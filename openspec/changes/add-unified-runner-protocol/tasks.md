# Implementation tasks

## 1. Workflow v2

- [x] 1.1 Parse `runs_on`, `image` and `env` in Rust and TypeScript, with the same refusals.
- [x] 1.2 Keep v1 digests. Add the v2 digest and shared test vectors.

## 2. Managed runners

- [x] 2.1 Map the three sizes to Fly machines.
- [x] 2.2 Deliver `env` and `GITFACET_ID_TOKEN` to the job only, and mask the token.
- [x] 2.3 Add the optional OpenTofu and workflow settings, off when incomplete.

## 3. External pools

- [x] 3.1 Add migration `0018_ci_runner_pools`.
- [x] 3.2 Add registration, poll and claim with signatures, leases and tenant isolation.
- [x] 3.3 Route jobs by labels and record refusals with a safe reason.
- [x] 3.4 Store, deliver and purge sealed secrets.
- [x] 3.5 Revoke ephemeral runners on completion.
- [x] 3.6 Add the admin API and the settings tabs.

## 4. Job identity

- [x] 4.1 Mint the token and publish discovery and keys.

## 5. Activation

- [ ] 5.1 Set `CI_JOB_OIDC_PRIVATE_KEY` in staging and production.
- [ ] 5.2 Run a live job with `gfct-runner` on staging, with and without a secret.
- [ ] 5.3 Exchange a job identity for credentials at one cloud provider.
