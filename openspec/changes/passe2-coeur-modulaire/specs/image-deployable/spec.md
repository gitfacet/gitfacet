## MODIFIED Requirements

### Requirement: Maintenance of josh's internal repository
When josh-proxy's local folder is given to it (`GITACL_JOSH_DIR`, set by `entrypoint.sh` in all-in-one mode), the gateway MUST count the pack files of josh's internal repository at the end of each operation and repack them live as soon as they reach `GITACL_REPACK_SOFT_PACKS` (default 20), without stopping josh or changing the view identifiers, with the verified command cited in `tests/phase0/README.md` (`git repack -d -n -l --cruft --no-write-bitmap-index`, mirror declared as an object alternate). `git repack -a -d` without `--cruft`, which deletes unreferenced objects, MUST NOT be run: it corrupts this repository. From `GITACL_REPACK_HARD_PACKS` (default 28) on, every new operation MUST wait for the end of the repack, 30 s at most, then receive HTTP 503 with `Retry-After: 5`, and `/ready` MUST answer 503. A repack that fails or takes longer than `GITACL_REPACK_TIMEOUT_SECS` (default 120) MUST be stopped and logged (`ALERTE entretien`), without falling back to another command. Each repack SHALL write a log line (packs before, after, duration). Without `GITACL_JOSH_DIR` (josh in another container), the gateway maintains nothing and says so at startup; josh-proxy then keeps its `--gc` option.

#### Scenario: repack threshold
- **GIVEN** josh's internal repository has 19 pack files
- **WHEN** a clone adds a twentieth
- **THEN** the gateway starts the repack, and the number of pack files goes back down

#### Scenario: long series of pushes on one instance
- **GIVEN** a fresh all-in-one instance
- **WHEN** 45 acceptable pushes and 45 clones are chained through the gateway on that same instance (`tests/e2e/run-endurance.sh`)
- **THEN** all succeed, never more than 28 pack files are observed, at least one repack is logged, and the josh-proxy error `The slotmap turned out to be too small with 32 entries` does not appear

#### Scenario: repack without effect on the views (19)
- **GIVEN** josh's internal repository exceeds the threshold and clones are in progress
- **WHEN** the gateway starts the repack
- **THEN** the in-progress clones succeed, the view heads keep their identifiers and the next push succeeds

#### Scenario: external josh
- **GIVEN** `GITACL_JOSH_URL` designates a josh-proxy in another container and `GITACL_JOSH_DIR` is absent
- **WHEN** the gateway starts
- **THEN** it writes a warning "no maintenance of josh packs" and serves normally

### Requirement: Repacking never concurrent with a push
Repacking josh-proxy's internal repository and processing a push MUST exclude each other per workspace, through a readers/writer lock: each push holds it in shared mode during its whole processing, the repack takes it in exclusive mode; it waits for the in-progress pushes to finish, and the following pushes wait for the repack to finish. Clones, fetches and rule reads MUST NOT take this lock below the hard threshold: live repacking during clones is the case verified in phase 0 (scenario 19).

#### Scenario: push arriving during a repack
- **GIVEN** the gateway has started a repack
- **WHEN** bob's authorized push arrives
- **THEN** it waits for the end of the repack, then succeeds

#### Scenario: clone during a repack
- **GIVEN** the gateway has started a repack and the internal repository has fewer than 28 pack files
- **WHEN** alice clones
- **THEN** the clone does not wait for the repack and succeeds

#### Scenario: simultaneous pushes around a repack
- **GIVEN** an instance whose josh internal repository has 19 pack files
- **WHEN** ten people push authorized changes to different folders at the same time
- **THEN** no push fails because of the repack: each one is accepted or refused with the `amont` code because `main` changed

### Requirement: Optional variables
The instance SHALL accept `GITACL_LISTEN` (listening address, default `0.0.0.0:8080`), `GITACL_BRANCH` (default `main`), `GITACL_JOSH_URL` (local josh-proxy, default `http://127.0.0.1:8000`), `GITACL_JOSH_DIR` (local josh folder, set by `entrypoint.sh`), `GITACL_REPACK_SOFT_PACKS`, `GITACL_REPACK_HARD_PACKS`, `GITACL_REPACK_TIMEOUT_SECS` (maintenance, defaults 20, 28, 120), `GITACL_STATE_DIR` (temporary working folder), `GITACL_UPSTREAM_USER` (default `x-access-token`), `UPSTREAM_BACKEND` (`github` or `local-git`, default `github`), `IDENTITY_PROVIDER` (`oidc` or `dev`, default `oidc`) and, with `oidc` only: `OIDC_ORG_ID` (only accept tokens of this organization, Clerk), `OIDC_USER_CLAIM` (claim that gives the name, default `email`), `OIDC_CLI_CLIENT_ID` (public OAuth client of the `gfct` CLI, advertised by the discovery), `OIDC_CLI_CLIENT_SECRET` (non-confidential secret of a "desktop application" client, published as is) and `PUBLIC_URL` (public address, `resource` field of the discovery). With `dev`, any `OIDC_*` or `ORG_DOMAIN` variable MUST stop the startup (`identite` capability). A module chosen by variable but absent from the image MUST stop the startup with the message `module absent de cette image : <nom>` ("module absent from this image").

#### Scenario: OIDC_* variable refused in dev
- **GIVEN** `IDENTITY_PROVIDER=dev` and `OIDC_ISSUER=https://accounts.google.com` defined
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and a message that cites `OIDC_ISSUER`

#### Scenario: CLI client advertised
- **GIVEN** `IDENTITY_PROVIDER=oidc` and `OIDC_CLI_CLIENT_ID=gfct-cli`
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the answer contains `gitfacet_cli_client_id` equal to `gfct-cli` (`identite` capability)
