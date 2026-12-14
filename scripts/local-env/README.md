# Local manual environment

This directory provides a one-command Docker Compose harness for the three GitFacet modes.
It reuses the pinned phase-0 upstream image and the E2E Rust gateway build, so Sandbox and OIDC
need no private registry login.

## Prerequisites

Docker Compose v2, Git, curl, OpenSSL, and Python 3 are required. The first gateway build can
take a few minutes while Cargo downloads dependencies.

## Start

```bash
bash scripts/local-env/up.sh                 # Sandbox, unverified dev identities
bash scripts/local-env/up.sh --oidc           # HTTPS mock issuer and RS256 tokens
cp scripts/local-env/.env.saas.example scripts/local-env/.env.saas
# Fill the Clerk, GitHub App, OIDC, and INTERNAL_API_SECRET values, then:
bash scripts/local-env/up.sh --saas
```

Sandbox and OIDC expose the gateway at `http://127.0.0.1:18080`, the inspectable authenticated
upstream at `http://127.0.0.1:18081`, and the repository `acme/company-brain.git`. OIDC tokens
are minted with `bash scripts/local-env/token.sh bob`. The token issuer is `https://idp:8443`
inside Docker, and the gateway trusts the generated CA automatically. The host-facing issuer is
only the published HTTPS IdP endpoint at `https://127.0.0.1:18443` for inspection.

The seed has three linear commits. Antoine is an administrator, Claire can read `rh/` except
`rh/direction/`, Bob can write `dev/`, and Alice gains `dev/` read access in commit 3. `dev/`
is intentionally closed to inherited root access so history cut-in-time is visible.

## Operations

```bash
bash scripts/local-env/status.sh
bash scripts/local-env/reset.sh
bash scripts/local-env/down.sh
bash scripts/local-env/down.sh --volumes
```

`--volumes` removes named Compose volumes and generated `.work/` and `clones/` directories.
The SaaS profile uses the local Postgres port `15432` and Next.js port `3000`.
