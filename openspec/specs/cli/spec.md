# cli — specification

> **Canonical specification** (source of truth). New capability, written on December 9, 2026 from the code of `cli/` (`gfct` binary) and [`cli/README.md`](../../../cli/README.md). It replaces the "web sign-in page" planned in the `mvp-phase-1` proposal. Decision: [ADR-005](../../../docs/adr/ADR-005-authentification-duale.md). Implementation status: `gfct auth login`, `gfct auth git-credential`, `gfct auth whoami`, and `gfct auth logout` are implemented, including OIDC Device Authorization Grant (RFC 8628). Removed compared to the proposal: the "sign-in in dev mode"; in `dev`, the identity is the HTTP Basic user name, put directly in the address (`http://bob:bob@localhost:8080/…`), without the CLI.

## Purpose

Allow a person to sign in once to a GitFacet gateway, then use `git` normally (`clone`, `fetch`, `push`) without ever copying a token by hand, in the manner of `gh auth login`. The CLI obtains an identity token from the company's OIDC issuer, keeps it on the workstation and provides it to `git` when needed.

Terms: **`gfct`** is the CLI binary. The **gateway** is the git-acl server. The **issuer** is the company identity provider (Clerk, Google…). The **RFC 9728 discovery** is the gateway's public document `/.well-known/oauth-protected-resource`, which gives the issuer and the OAuth client to use (`identite` capability). **PKCE** ("S256") is a standard mechanism that prevents a third party from using an intercepted sign-in code; **`state`** and **`nonce`** are two random values that bind the issuer's answer to the CLI's request. The **loopback** is the `127.0.0.1` address of the workstation itself. A **credential helper** is a program that `git` calls to get (`get`) or forget (`erase`) a password. The **origin** of an address is the triple protocol, host and port (`https://git.acme.test`).

## Requirements

### Requirement: Sign-in through discovery
`gfct auth login --url <gateway>` SHALL read `GET <gateway>/.well-known/oauth-protected-resource` and take from it the issuer (`authorization_servers[0]`), the CLI's OAuth client (`gitfacet_cli_client_id`) and, if present, its public secret (`gitfacet_cli_client_secret`). If the gateway advertises nothing (for example in `dev`, where the address answers 404), the CLI MUST stop with a message that suggests `--issuer` and `--client-id`; these options, if both are given, replace the discovery. The issuer MUST be https. The CLI SHALL then read `<issuer>/.well-known/openid-configuration` to learn the sign-in and token exchange addresses.

#### Scenario: sign-in without options
- **GIVEN** the gateway `https://git.acme.test` advertises `authorization_servers = ["https://clerk.acme.test"]` and `gitfacet_cli_client_id = "gfct-cli"`
- **WHEN** alice runs `gfct auth login --url https://git.acme.test`
- **THEN** the CLI opens the sign-in page of `https://clerk.acme.test` for the client `gfct-cli`

#### Scenario: gateway without discovery
- **GIVEN** a gateway in `IDENTITY_PROVIDER=dev`
- **WHEN** `gfct auth login --url http://localhost:8080` is run
- **THEN** the CLI stops with a non-zero code and a message that cites `--issuer` and `--client-id`

### Requirement: Gateway address
`--url` SHALL accept an origin (`https://git.acme.test`), a host alone (implicit https) or a repository address (the path is ignored). The `http` protocol MUST be refused except on the loopback (`localhost`, `127.0.0.1`, `[::1]`, `*.localhost`).

#### Scenario: http refused outside the loopback
- **WHEN** `gfct auth login --url http://git.acme.test` is run
- **THEN** the CLI stops with a non-zero code, without storing anything

### Requirement: Sign-in through authorization code, PKCE, state and nonce
The CLI SHALL open in the browser (`$BROWSER` if defined; `--no-browser` to only display the address) a sign-in request with a PKCE S256 challenge, a random `state` and `nonce`, and a callback on `http://127.0.0.1:<port>/callback` (`--callback-port`, random port by default). A callback whose `state` differs MUST be refused. After exchanging the code, the CLI MUST check that the identity token carries the same `nonce` and that its audience (`aud`) contains the CLI client; the other token checks remain with the gateway. Scopes: `openid email profile offline_access`; with Google, `openid email` and `access_type=offline`.

#### Scenario: forged callback
- **GIVEN** a sign-in pending on the loopback
- **WHEN** a request arrives on `/callback` with a different `state`
- **THEN** the CLI does not use it to obtain a token

### Requirement: OIDC device authorization
When `gfct auth login --device` is used, or when an ephemeral loopback callback cannot be bound and the issuer advertises `device_authorization_endpoint`, the CLI SHALL use the RFC 8628 device authorization grant. It SHALL display sanitized verification instructions, optionally open the complete verification URI, poll with the advertised interval, handle `authorization_pending` and `slow_down`, and stop cleanly for denial, expiry, or other OAuth errors. The device flow SHALL validate `iss`, `aud`, and `exp` on the returned ID token, apply the same first-login confirmation as the loopback flow, store tokens under the gateway origin, and configure git unless `--skip-git-config`. If the endpoint is absent, the CLI MUST report that the issuer does not advertise `device_authorization_endpoint`.

#### Scenario: device sign-in
- **GIVEN** the issuer advertises a valid `device_authorization_endpoint`
- **WHEN** alice runs `gfct auth login --url https://git.acme.test --device`
- **THEN** the CLI prints a user code, waits for approval, validates the returned ID token, and stores the session for that origin

#### Scenario: device endpoint unavailable
- **WHEN** `--device` is used with an issuer that does not advertise `device_authorization_endpoint`
- **THEN** the CLI stops with a message naming `device_authorization_endpoint`

### Requirement: Local storage per origin
The CLI SHALL store, for the exact origin of the gateway, the identity token, the refresh token if any, the issuer, the client and the token exchange address, in `~/.config/gitfacet/hosts.json` (`$GF_CONFIG_DIR` or `$XDG_CONFIG_HOME` to change the folder). This file MUST be created with permissions 0600 (readable by its owner only). The token MUST NOT be written into the `git` configuration.

#### Scenario: two gateways
- **GIVEN** alice has signed in to `https://git.acme.test` then to `https://git.autre.test`
- **WHEN** `git` asks for a password for `https://git.autre.test`
- **THEN** it receives the token of `git.autre.test`, never that of `git.acme.test`

### Requirement: git configuration for the gateway only
Unless `--skip-git-config`, the CLI SHALL add to the global `git` configuration, for the gateway's origin only, an empty `helper =` line (which discards inherited helpers, such as the system keychain) followed by `helper = !'<path to gfct>' auth git-credential`.

Unless `--skip-git-config`, the CLI SHALL also atomically write an owner-only (`0600`, inside `<config_dir>/git` mode `0700`) per-origin managed gitconfig file (`<sanitized-origin>-<16-hex-sha256>.gitconfig`) containing `pull.rebase = true` and `rebase.autoStash = true`, and register it idempotently in global `git` configuration under `includeIf.hasconfig:remote.*.url:<origin>/**.path`. Those settings MUST apply only to repositories with a remote under `<origin>/` and MUST NOT affect repositories hosted on other origins.

#### Scenario: clone after sign-in
- **GIVEN** alice has run `gfct auth login --url https://git.acme.test`
- **WHEN** she runs `git clone https://git.acme.test/acme/company-brain.git`
- **THEN** `git` obtains the token through `gfct` without asking her anything, and the clone succeeds with her permissions

#### Scenario: domain-scoped pull.rebase and rebase.autoStash
- **GIVEN** alice has run `gfct auth login --url https://git.acme.test`
- **WHEN** she checks `git config --get pull.rebase` and `git config --get rebase.autoStash` in a repository whose remote is `https://git.acme.test/acme/company-brain.git`, and in another repository whose remote is `https://github.com/acme/company-brain.git`
- **THEN** both settings evaluate to `true` in the `git.acme.test` repository and remain unset in the `github.com` repository

### Requirement: Git defaults for clone and sync
`gfct clone` and `gfct sync` SHALL apply command-scoped `core.hooksPath=/dev/null`, `core.fsmonitor=false`, `protocol.file.allow=never`, `protocol.ext.allow=never` and `http.followRedirects=false` by default, preserving credential helpers. For an explicit local path or `file://` source, clone SHALL use `protocol.file.allow=user`. Setup SHALL read the actual hooks path before installing the pre-rebase guard.

Clone SHALL disable external filter drivers visible in Git configuration before cloning and retain built-in attribute handling, including line endings. LFS pointers may remain in the checkout. Clone does not request external diffs or change `diff.external`. Filters enabled only by the new checkout or used by subsequent syncs remain outside this protection.

#### Scenario: a recursive clone requests a local submodule
- **WHEN** a recursive clone from HTTP or an explicit local source requests a `file://` submodule
- **THEN** Git refuses the submodule transport

#### Scenario: the operator explicitly allows an initial redirect
- **WHEN** the operator runs `gfct clone <url> -- -c http.followRedirects=initial`
- **THEN** the leading `-c` setting takes precedence during clone and Git saves it in the new repository
- **AND** subsequent `gfct sync` commands still refuse redirects

### Requirement: Credential helper
`gfct auth git-credential get` SHALL return the identity token only if the protocol, host and port requested by `git` are exactly those of a stored gateway. If the token expires in less than 2 minutes, the CLI SHALL renew it with the refresh token; without a valid refresh token, it MUST return nothing and invite the user to run `gfct auth login` again. `erase` SHALL erase the identity token only if it is the one `git` reports as refused; `git` only calls it after a 401, never after a 503 (`identite` capability).

#### Scenario: transparent renewal
- **GIVEN** alice's token expires in 1 minute and a refresh token is stored
- **WHEN** she runs `git fetch`
- **THEN** the CLI obtains a new token, stores it and returns it to `git`

#### Scenario: gateway unavailable
- **GIVEN** the gateway answers 503 because the issuer is unreachable
- **WHEN** alice runs `git fetch`
- **THEN** `git` fails without calling `erase` and the token stays stored

### Requirement: Sign-out and current identity
`gfct auth logout --url <gateway>` SHALL remove the active profile for the normalized origin (or a named profile with `--profile`), and once no profiles remain for that origin SHALL unset `credential.<origin>.helper`, unset `includeIf.hasconfig:remote.*.url:<origin>/**.path`, and remove the managed `<config_dir>/git/<sanitized-origin>-<16-hex-sha256>.gitconfig` file if present. `--url <gateway> --all` SHALL remove every profile and clean up git configuration for that origin. `--all` alone SHALL remove every stored session and clean up git configuration for every removed origin. `--skip-git-config` SHALL leave both global git configuration and managed `.gitconfig` files unchanged. Logout SHALL be idempotent.

`gfct auth whoami` SHALL display every stored gateway, or the selected normalized origin with `--url`, including sanitized identity, issuer, OAuth client, token status, UTC RFC-3339 expiry, relative time, and refresh-token presence. `--json` SHALL emit the same information under a `hosts` array. Empty stores SHALL succeed with a clean message or `{"hosts":[]}`. Raw ID tokens, refresh tokens, and client secrets MUST never be emitted.

#### Scenario: sign-out
- **GIVEN** alice has a single signed-in profile for `https://git.acme.test`
- **WHEN** she runs `gfct auth logout --url https://git.acme.test`
- **THEN** `hosts.json` no longer contains that origin and `git` no longer configures it

#### Scenario: current identity
- **GIVEN** alice has sessions for two gateways
- **WHEN** she runs `gfct auth whoami --json`
- **THEN** the CLI returns both origins and their sanitized identity and token status without exposing token material

### Requirement: OAuth client declared at the issuer
The CLI client SHALL be a public client (without a confidential secret), with PKCE, a callback address on the loopback `http://127.0.0.1/callback` whatever the port, and renewal allowed. Its identifier MUST be in the gateway's `OIDC_AUDIENCES`. With Google, it is a "desktop application" client, whose non-confidential secret is published through `OIDC_CLI_CLIENT_SECRET` or passed with `--client-secret`.

#### Scenario: client absent from OIDC_AUDIENCES
- **GIVEN** `OIDC_AUDIENCES` does not contain the identifier of the CLI client
- **WHEN** alice signs in then runs `git fetch`
- **THEN** the gateway refuses the token with HTTP 401

### Requirement: Validate a repository tree
`gfct validate [PATH] [--read-compat] [--json]` SHALL inspect a Git worktree or plain directory using the shared ACL validator. Strict mode enforces push format rules. Read-compat mode accepts legacy policy syntax while still enforcing size, encoding, cross-file, and compilation checks.

#### Scenario: valid tree
- **GIVEN** a valid Git worktree or plain directory
- **WHEN** `gfct validate` runs
- **THEN** it exits 0 and prints a human summary or JSON with `valid: true`

#### Scenario: invalid tree
- **GIVEN** a malformed or incomplete policy tree
- **WHEN** `gfct validate` runs
- **THEN** it exits 1 and prints sorted issues, or JSON with `valid: false`

#### Scenario: ignored files and compatibility
- **GIVEN** a Git worktree with ignored files or a legacy policy tree
- **WHEN** validation runs
- **THEN** ignored files are excluded and `--read-compat` accepts the legacy syntax

## Multi-profile authentication

Each gateway origin stores an `active` profile name and a `profiles` map in `hosts.json` with owner-only permissions.

`auth login --profile NAME` validates a profile name and updates only that profile. Without the option, the profile name comes from the sanitized email claim truncated to 64 characters or `default`. A successful login activates the selected profile while preserving sibling profiles.

`auth switch` selects a gateway with `--url`, or automatically when exactly one gateway is stored. `--profile` and its `--user` alias select a profile by exact name or unique email. With two profiles and no profile option, the command toggles to the other profile. Three or more profiles require an interactive selection or an explicit profile in non-interactive use.

`auth whoami` and `auth status` report every profile, its active flag, identity, issuer, client ID, token state, UTC expiry, relative expiry, and refresh-token presence. Token and client-secret values are never printed.

`auth logout` accepts `--url`, `--profile`, or `--all`. Removing an active profile promotes a remaining profile. Git configuration (both `credential.<origin>.helper` and the domain-scoped `includeIf` entry plus its managed `.gitconfig` file) is removed only when the final profile for an origin is removed, unless `--skip-git-config` is supplied. `--all` removes all profiles and cleans up git configuration for every removed origin.

The credential helper honors a trimmed, non-empty `GF_PROFILE` value and uses only that profile. Unknown values fail closed. Without `GF_PROFILE`, it uses the active profile. Refresh and erase mutate only the selected profile.
