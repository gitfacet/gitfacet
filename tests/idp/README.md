# Identity Provider Simulation

Runs identity tokens (OpenID Connect ID tokens, signed JWT format) through the **exact same
checks as in production**: provider discovery, public key retrieval (JWKS), and verification of
signature, issuer, audience, timestamps, Google Workspace domain (`hd`), and verified email.
Only the provider URL changes; there is no test mode in the verifier.

This suite covers the gateway's `oidc` identity provider. Since the 2026-12-09 architecture
review, identity is a pluggable component and the product also ships a `dev` provider (the HTTP
password is treated as the login), never active by default: the "no test mode in the product"
rule was amended by decision D32 in `openspec/changes/mvp-phase-1/design.md`. It remains true for
the `oidc` verifier. The `gitacl-cli` OAuth client in cases 2 and 26 is an application registered
in the identity provider, not the git-acl CLI binary.

## Prerequisites

Docker (arm64 or amd64), Node 22+ and npm, `openssl`, `git`, `curl`. Nothing is installed
globally: the only dependency (`jose`) goes into `tests/idp/node_modules`.

## Command

```bash
tests/idp/run.sh
```

Exits 0 if all 29 cases produce the expected result, 1 otherwise, 2 if prerequisites are missing.
The script creates a test certificate, starts the mock provider (compose project `gitacl-idp`,
random host port, set `GITACL_IDP_PORT` to pin it), runs all cases, then deletes containers,
network, and temporary files (`.work/`), even on failure.

## Components

| File | Role |
|---|---|
| `compose.yaml` | Mock provider `ghcr.io/navikt/mock-oauth2-server:7.0.1@sha256:eb07a0a6…3390`, served over HTTPS |
| `verifier.mjs` | Reference verifier: the checks the gateway must enforce |
| `handmade-idp.mjs` | Handmade provider (test-generated keys) for key rotation |
| `gateway-stub.mjs` | Minimal gateway stub: token in HTTP Basic password, then `git http-backend` |
| `cases.mjs` | Test cases and final summary table |

Pinned dependency: `jose` 6.2.18 (`package-lock.json`, installed via `npm ci`).

## Covered Cases

| # | Case | Expected |
|---|---|---|
| 1 | Valid identity, full browser login flow (authorization code + PKCE) | accepted, `alice` |
| 2 | Second identity, CLI OAuth client | accepted, `bob` |
| 3 | Foreign `hd` domain | rejected |
| 4 | Missing `hd` (personal Gmail account) | rejected |
| 5 | Unverified email | rejected |
| 6 | Missing email | rejected |
| 7 | Email from a secondary domain despite matching `hd` | rejected |
| 8 | Expired token | rejected |
| 9 | Token lifetime exceeding one hour | rejected |
| 10 | Issued in the future | rejected |
| 11 | Foreign `aud` audience | rejected |
| 12 | Multiple audiences | rejected |
| 13 | Foreign `iss` issuer | rejected |
| 14 | `nonce` from another browser session | rejected |
| 15 | Unlisted service account | rejected |
| 16 | Signed by unknown key | rejected |
| 17 | Unsigned (`alg: none`) | rejected |
| 18 | Signed with HMAC using the public key as secret | rejected |
| 19 | Payload modified after signing | rejected |
| 20 | Listed service account (headless agent) | accepted, `agent-ci` |
| 21-22 | Before and after provider key rotation | accepted |
| 23 | Known key ID, different key material | rejected |
| 24 | Discovery document announcing a different issuer | rejected at startup |
| 25 | `http` issuer URL | rejected at startup |
| 26-27 | Real `git clone` with token (human, then agent) as password | succeeds |
| 28-29 | `git clone` with expired token, then without token | fails |
