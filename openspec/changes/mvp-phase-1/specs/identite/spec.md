## Purpose

Define how the git-acl gateway establishes who performs a Git operation, without a signing secret of its own and without state. Identity is an **interchangeable building block** behind a single interface (architecture discussion of 12/9/2026): the gateway hands the building block the token received from `git` and asks it a single question, "who made this request?". This capability defines this interface, what the building block returns, the boundary with the rest of the gateway, then the two providers of the MVP: `dev` (the token is the identifier) and `oidc` (Google Workspace identity token, 18 checks).

What is agreed and what is proposed: the principle of an interchangeable building block, its interface "take this token and tell me who made the request" and the existence of a trivial provider where the token is the identifier are agreed by the discussion of 12/9/2026. The names `IDENTITY_PROVIDER`, `dev` and `oidc`, the exact text of the `dev` provider's warning, the typed answer and the third answer "unavailable" are **proposed, to be confirmed**; the requirements below are written with these names to stay verifiable.

General terms: the **identity building block** is the part of the gateway that recognizes the bearer of a token; a **provider** (`oidc` or `dev`, in code font) is an implementation of this building block, chosen by configuration. The answer **"unavailable"** means that the building block cannot decide because a service it depends on does not answer (for example Google's public keys); it is neither an identity nor a refusal. The **core** is all the rest of the gateway: reading the repository, resolving permissions, filtered view, push control. The **token** is what `git` presents as a password. HTTP Basic is the standard way in which `git` sends a user name and a password. A **relay** (load balancer, reverse proxy) is a server placed in front of the gateway that forwards requests to it. HTTP codes cited: 400 bad request, 401 unauthenticated, 404 not found, 503 service unavailable.

Terms of the `oidc` provider: OIDC (OpenID Connect) is the standard "Sign in with Google" protocol. The "identity provider" is the external service that authenticates people (Google Workspace in production); its "issuer" is its official address. An "identity token" (ID token) is a small text signed by this service, in the JWT format (JSON Web Token: three encoded parts separated by dots), which contains fields: `iss` (issuer), `aud` (intended recipient), `exp` (expiry), `iat` (issue date), `email`, `email_verified` (the provider has verified the address), `hd` (Google Workspace domain of the person, absent for a personal account or a service account), `nonce` (random value tying the token to a browser sign-in). A "service account" is a Google account intended for a program. The "authorization code with PKCE" flow is the standard sign-in of a website: the provider returns a one-time code, which only the gateway can exchange for the token thanks to a secret value drawn at the start, the "PKCE verifier". `state` is a random value that protects the return against a sign-in started by a third party. Cookie attributes: the `__Host-` prefix makes the browser only send it to this exact address, in https; `HttpOnly` makes it unreadable by the page's scripts; `Secure` reserves it to https; `SameSite=Lax` sends it on the return from Google but not on requests started by other sites.

The 18 checks: check 18 (reading the token in the password) is done by the core for any provider; checks 1 to 17 are those of the `oidc` provider, except the second half of check 14 (the account must be declared in `.org/agents.yaml`), done by the core. The numbers in parentheses refer to the cases of `tests/idp/cases.mjs`, the test suite of the `oidc` provider. Domain of the organization in the examples: `acme.test`; public address of the gateway: `https://git.acme.test`.

## ADDED Requirements

### Requirement: Identity building block interface
For each Git request, the gateway SHALL ask the identity building block a single question, "who made this request?", with the token received from `git` as its only input. The building block MUST return a single one of three answers: an identity; a refusal, which gives HTTP 401; "unavailable", which gives HTTP 503 without falling back to another provider. The building block MUST NOT decide any permission nor read the repository: declared agents, groups, `@all` and super-admins stay in the core.

#### Scenario: identity returned then permissions computed by the core
- **GIVEN** the `dev` provider is active
- **WHEN** bob runs `git clone` with `bob` as the password
- **THEN** the building block returns the person `bob`, without knowing anything about his permissions
- **AND** the core computes his view from `.org/` and the `.permissions` of the repository

#### Scenario: refusal by the building block
- **WHEN** the building block refuses the presented token
- **THEN** the gateway answers HTTP 401 and the core reads neither the permissions nor the view

#### Scenario: identity provider down, token kept
- **GIVEN** the `oidc` provider is active, alice has recorded a valid token in git's credential helper, and the address of Google's public keys no longer answers at the moment the building block must reload them
- **WHEN** alice runs `git fetch`
- **THEN** the building block returns "unavailable" and the gateway answers HTTP 503, without a `WWW-Authenticate` header
- **AND** `git` displays a server error, not `Authentication failed`, and does not request the erasure of the recorded token (it only does so after an HTTP 401)
- **AND** no other provider is tried

### Requirement: Shape of the returned identity
The building block SHALL return a typed identity: "person" with an identifier matching `^[a-z0-9][a-z0-9._-]*$` without the `agent-` prefix; "agent designated by its email", in lowercase, with exactly one `@`; "agent designated by its identifier", matching `^agent-[a-z0-9][a-z0-9._-]*$`. Any answer without a type, or whose value does not respect the shape of its type, MUST be treated as a refusal. A person SHALL count as a human of the organization, covered by `@all`.

#### Scenario: person covered by @all
- **GIVEN** `/.permissions` gives `@all: read` and the building block returns the person `zoe`, absent from all the files of `.org/`
- **WHEN** zoé clones
- **THEN** she receives the rights granted to `@all`

#### Scenario: malformed answer treated as a refusal
- **WHEN** the building block returns the person `Alice`, the person `agent-brain`, the agent designated by its email `agent-brain` (no `@`) or `a@b@acme.test` (two `@`), or the agent designated by its identifier `brain`
- **THEN** the gateway answers HTTP 401

### Requirement: Agents recognized by the core
When the building block returns an agent, the gateway SHALL look it up in `.org/agents.yaml` at the head of `main` read by the request, according to the received type only: an agent designated by its email among the keys of the table, never among its values; an agent designated by its identifier among the values, never among its keys. If found, the identity is the identifier of the table, of type agent. If absent, the gateway MUST answer HTTP 401, as for a refused token.

#### Scenario: declared agent
- **GIVEN** `.org/agents.yaml` maps `brain-reader@acme-ci.iam.gserviceaccount.com` to `agent-brain`
- **WHEN** the building block returns the agent designated by its email `brain-reader@acme-ci.iam.gserviceaccount.com`, or the agent designated by its identifier `agent-brain`
- **THEN** the identity is the agent `agent-brain`

#### Scenario: email that imitates an agent identifier
- **GIVEN** the `oidc` provider is active with an issuer other than Google, and `.org/agents.yaml` maps `brain-reader@acme-ci.iam.gserviceaccount.com` to `agent-brain`
- **WHEN** a valid token without `hd` whose `email` field is `agent-brain` is presented
- **THEN** the `oidc` provider refuses the token, since this email does not have exactly one `@`, and the gateway answers HTTP 401
- **AND** if a building block nevertheless returned the agent designated by its email `agent-brain`, the core would only look it up among the keys of the table, would not find it, and would answer HTTP 401: the bearer does not become `agent-brain`

#### Scenario: agent removed from the table
- **GIVEN** a super-admin removes `agent-brain` from `.org/agents.yaml`
- **WHEN** the agent runs `git fetch` with a token accepted by the building block
- **THEN** the gateway answers HTTP 401

### Requirement: Token invisible to the rest of the product
Permission resolution, the filtered view and push control SHALL only depend on the identity returned by the building block. They MUST NOT read the token. The token MUST NOT be forwarded to josh-proxy or to the upstream repository, nor written in the log.

#### Scenario: same identity, same view, whatever the provider
- **GIVEN** the same repository at the same head
- **WHEN** alice clones once through an instance in `dev` with the token `alice`, and once through an instance in `oidc` with a valid token of `alice@acme.test`
- **THEN** both clones have the same files and the same commit identifiers

### Requirement: Choice of the identity provider
An instance SHALL use a single provider, chosen by `IDENTITY_PROVIDER`: `oidc` if the variable is absent, otherwise its value, which MUST be exactly `oidc` or `dev`. Any other value, including case variants or spaces, MUST stop the process with `configuration invalide : IDENTITY_PROVIDER doit valoir oidc ou dev` ("invalid configuration: IDENTITY_PROVIDER must be oidc or dev").

#### Scenario: variable absent
- **GIVEN** `IDENTITY_PROVIDER` is not defined
- **WHEN** the container starts
- **THEN** the active provider is `oidc`

#### Scenario: approximate value refused
- **GIVEN** `IDENTITY_PROVIDER=Dev`, or `IDENTITY_PROVIDER=test`
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and the message `configuration invalide : IDENTITY_PROVIDER doit valoir oidc ou dev`

### Requirement: dev provider, the token is the identifier
With the `dev` provider, the token SHALL be the identifier itself, taken as is, without lowercasing or trimming spaces. If it matches `^[a-z0-9][a-z0-9._-]*$`, the provider returns an agent designated by its identifier when it starts with `agent-`, a person otherwise; any other token, empty included, MUST be refused. It never returns an agent designated by its email, nor "unavailable". It performs no other check.

#### Scenario: person
- **GIVEN** the `dev` provider is active
- **WHEN** alice runs `git clone` with any user name and `alice` as the password
- **THEN** the clone succeeds with the human identity `alice` and her rights

#### Scenario: non-conforming identifier
- **GIVEN** the `dev` provider is active
- **WHEN** a client presents `Alice`, `élodie`, ` alice` or a Google identity token as the password
- **THEN** the gateway answers HTTP 401

#### Scenario: agent subject to its declaration
- **GIVEN** the `dev` provider is active and `.org/agents.yaml` maps an account to `agent-brain` only
- **WHEN** a client presents `agent-brain`, then `agent-inconnu`
- **THEN** the first one obtains the identity `agent-brain`, the second one receives HTTP 401

#### Scenario: anyone can take any identity
- **GIVEN** the `dev` provider is active and `etienne` is a super-admin
- **WHEN** any client that reaches the instance presents `etienne`
- **THEN** it obtains etienne's super-admin rights; this is the reason for the safeguards of the `dev` provider

### Requirement: dev provider never implicit
The `dev` provider MUST NOT be chosen by default, nor as a fallback when the `oidc` provider is misconfigured or the identity provider is unreachable. It SHALL only be active if `IDENTITY_PROVIDER` is exactly `dev`. With `dev`, the presence of an `OIDC_*` variable MUST stop the startup with `configuration invalide : variables OIDC_* interdites avec IDENTITY_PROVIDER=dev : <noms>` ("invalid configuration: OIDC_* variables forbidden with IDENTITY_PROVIDER=dev: <names>"), so that a production configuration switched by mistake does not start.

#### Scenario: incomplete oidc configuration
- **GIVEN** `IDENTITY_PROVIDER` is not defined and `OIDC_CLIENT_ID` is missing
- **WHEN** the container starts
- **THEN** the process stops with `configuration invalide : OIDC_CLIENT_ID est obligatoire` ("invalid configuration: OIDC_CLIENT_ID is mandatory"), without switching to `dev`

#### Scenario: identity provider unreachable
- **GIVEN** the `oidc` provider is active and Google does not answer
- **WHEN** alice presents `alice` as the password
- **THEN** `/ready` answers HTTP 503 and alice's request receives HTTP 401, since `alice` does not have the shape of an identity token and is refused without reaching Google; no fallback to `dev` takes place
- **AND** a well-formed identity token presented at the same moment receives HTTP 503 ("unavailable" answer), never the identity that `dev` would give it

#### Scenario: production configuration switched to dev by mistake
- **GIVEN** a complete `oidc` configuration, with `OIDC_CLIENT_ID` and `OIDC_CLIENT_SECRET`, in which `IDENTITY_PROVIDER` was changed to `dev`
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and `configuration invalide : variables OIDC_* interdites avec IDENTITY_PROVIDER=dev : OIDC_CLIENT_ID, OIDC_CLIENT_SECRET`, without serving any request

### Requirement: dev provider flagged
With the `dev` provider, the gateway MUST write at startup, on the error output and in the log (a JSON startup line), the warning `ATTENTION : fournisseur d'identité dev actif : le mot de passe est pris pour l'identité, n'importe qui peut se faire passer pour n'importe qui ; ne jamais exposer cette instance à un réseau non maîtrisé` ("WARNING: dev identity provider active: the password is taken as the identity, anyone can impersonate anyone; never expose this instance to an uncontrolled network"). Each operation log line MUST carry `fournisseur` set to `dev`.

#### Scenario: startup in dev
- **GIVEN** `IDENTITY_PROVIDER=dev`
- **WHEN** the container starts
- **THEN** the error output contains the full warning
- **AND** the log (standard output) contains a JSON startup line that carries `fournisseur` set to `dev` and the full warning

#### Scenario: reminder on each operation
- **GIVEN** the `dev` provider is active
- **WHEN** bob runs `git fetch`
- **THEN** the log line of the operation carries `fournisseur` set to `dev`

### Requirement: dev provider documented as dangerous
The documentation of the `dev` provider MUST say: that it only serves for development, local demos and building the CLI; that anyone who reaches the instance can take any identity there, super-admin included, without expiry; that an instance in `dev` must never be exposed to a network one does not control; and that it must never point to a repository that contains real or sensitive data.

#### Scenario: deployment documentation
- **WHEN** one reads the section of the documentation that presents `IDENTITY_PROVIDER=dev`
- **THEN** it contains these four warnings before any command example

### Requirement: Token presented by git
For any Git operation, whatever the provider, the gateway SHALL read the token in the password of the HTTP Basic authentication, ignore the user name (check 18) and hand the token to the building block. Without credentials, or on a refusal by the building block or the core, it MUST answer HTTP 401 with `WWW-Authenticate: Basic realm="git-acl"` (which asks `git` for a name and a password), without saying which check failed; on "unavailable", HTTP 503 without this header.

#### Scenario: clone without a token (29)
- **WHEN** zoé runs `git clone https://git.acme.test/company-brain.git` without recorded credentials
- **THEN** the gateway answers HTTP 401 and `git` asks for a user name and a password

#### Scenario: clone with the token as password (26)
- **WHEN** bob types any user name and pastes his token as the password
- **THEN** the clone succeeds with the identity `bob`

### Requirement: Only accepted proof of identity (oidc provider)
With the `oidc` provider, the gateway SHALL accept as the only proof of identity an identity token signed by the configured issuer (`OIDC_ISSUER`). It MUST NOT accept a password, an SSH key, a GitHub token or an OAuth access token (token that gives access to Google services, distinct from the identity token). Whatever the provider, it MUST NOT own a signing key of its own.

#### Scenario: Google access token refused
- **GIVEN** the `oidc` provider is active
- **WHEN** bob presents as the password a Google access token (`ya29.…`) and not an identity token, then runs `git clone https://git.acme.test/company-brain.git`
- **THEN** the gateway answers HTTP 401 and `git` displays `Authentication failed`

### Requirement: Issuer check (oidc provider)
With the `oidc` provider, the process MUST stop with a non-zero code and a message `configuration invalide : …` that names the variable and the value at fault if the issuer is not an https address (check 1) or if the `issuer` field of its discovery document (`/.well-known/openid-configuration`) differs from the configured issuer (check 2). Issuer unreachable: network outage; a well-formed token is then "unavailable" (503).

#### Scenario: issuer in http (25)
- **GIVEN** `OIDC_ISSUER=http://idp.acme.test`
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and the message `configuration invalide : OIDC_ISSUER doit être en https : http://idp.acme.test` ("invalid configuration: OIDC_ISSUER must be in https: …")

#### Scenario: inconsistent discovery (24)
- **GIVEN** the discovery document of the configured issuer advertises another `issuer`
- **WHEN** the container starts
- **THEN** the process stops with a message `configuration invalide : …` that cites the advertised issuer and the expected issuer

#### Scenario: issuer unreachable at startup
- **GIVEN** the identity provider does not answer
- **WHEN** the container starts
- **THEN** the process stays alive, `/ready` answers HTTP 503, and the instance becomes ready without a restart as soon as the provider answers
- **AND** until then, a `git clone` with a well-formed identity token receives HTTP 503, not HTTP 401

### Requirement: Public keys of the provider (oidc provider)
The `oidc` provider SHALL read the public keys of the identity provider at the `jwks_uri` address of the discovery document, which MUST be in https, keep them in memory, and reload them when a token designates an unknown key identifier (`kid`) (check 3). A token whose key remains not found after a successful reload MUST be refused. If the reload fails because the key address does not answer, the provider MUST return "unavailable" (HTTP 503), never a refusal.

#### Scenario: key rotation (21, 22)
- **GIVEN** the gateway has the provider's key A in memory
- **WHEN** the provider publishes a key B and signs alice's token with B
- **THEN** the gateway reloads the keys and accepts the token

#### Scenario: unknown key (16)
- **WHEN** a token signed by a key that the provider does not publish is presented
- **THEN** it is refused with HTTP 401

#### Scenario: rotation during an outage of the key address
- **GIVEN** the gateway has key A in memory, the provider now signs with a key B, and the key address does not answer
- **WHEN** alice presents a token signed with B, then bob a valid token signed with A
- **THEN** alice receives HTTP 503 and her token stays recorded on her side; bob is accepted, his key being already in memory

### Requirement: Algorithm and signature (oidc provider)
Only the RS256 signing algorithm (RSA signature with a SHA-256 fingerprint, Google's) SHALL be accepted; `none` and HMAC signatures (shared key) MUST be refused (check 4). The signature MUST be valid for the key that the token designates (check 5).

#### Scenario: token without signature (17)
- **WHEN** a token with the header `alg: none` is presented
- **THEN** it is refused with HTTP 401

#### Scenario: algorithm confusion (18)
- **WHEN** a token signed in HMAC with the provider's public key as the secret is presented
- **THEN** it is refused with HTTP 401

#### Scenario: content modified after signature (19, 23)
- **WHEN** a token of alice whose email was replaced with `carole@acme.test` is presented, or a token signed by another key carrying a known `kid`
- **THEN** it is refused with HTTP 401

### Requirement: Issuer and recipient of the token (oidc provider)
The `iss` field MUST be equal to the configured issuer; the value `accounts.google.com` (without https) SHALL also be accepted if and only if the configured issuer is Google (check 6). The `aud` field MUST contain a single value, equal to `OIDC_CLIENT_ID` (token obtained through the sign-in page) or to `PUBLIC_URL` (agent token) (check 7).

#### Scenario: foreign issuer (13)
- **WHEN** a token whose `iss` is `https://evil.example` is presented
- **THEN** it is refused with HTTP 401

#### Scenario: foreign or multiple recipient (11, 12)
- **WHEN** a token whose `aud` is `autre-appli`, or `[OIDC_CLIENT_ID, "autre-appli"]`, is presented
- **THEN** it is refused with HTTP 401

### Requirement: Token dates (oidc provider)
The token MUST be refused if `exp` is exceeded by more than 60 seconds (tolerance for skewed clocks) (check 8), if `iat` is in the future by more than 60 seconds (check 9), or if `exp - iat` exceeds 3600 seconds (check 10). These three values are fixed.

#### Scenario: expired token (8, 28)
- **GIVEN** alice obtained her token 1 h 05 min ago
- **WHEN** she runs `git pull`
- **THEN** the gateway answers HTTP 401 and `git` displays `Authentication failed`

#### Scenario: excessive lifetime or future issue (9, 10)
- **WHEN** a token valid for 30 days, or issued in an hour, is presented
- **THEN** it is refused with HTTP 401

### Requirement: Nonce of the browser sign-in (oidc provider)
For a token received on the return of the browser sign-in, the `nonce` field MUST be equal to the one that the gateway placed in the cookie of this sign-in (check 11). A token presented to `git` is not subject to this check.

#### Scenario: nonce of another session (14)
- **WHEN** the sign-in return brings a token whose `nonce` differs from the one in the cookie
- **THEN** the page displays `connexion refusée : nonce différent` ("sign-in refused: different nonce") with HTTP 401 and no token is displayed

### Requirement: Email present and verified (oidc provider)
The `email` field MUST be present (check 12) and `email_verified` MUST be true, as the boolean `true` or the string `"true"` (check 13). The email SHALL be lowercased before any other use.

#### Scenario: email absent or not verified (5, 6)
- **WHEN** a token without `email`, or with `email_verified: false`, is presented
- **THEN** it is refused with HTTP 401

### Requirement: Recognition of an agent (oidc provider)
If `hd` is absent, the `oidc` provider SHALL return the agent designated by the email of the token, provided that this email has exactly one `@` and, when the configured issuer is Google, ends with `.gserviceaccount.com`; otherwise it MUST refuse the token. It MUST NOT return an agent designated by its identifier. The core then checks the declaration in `.org/agents.yaml` ("Agents recognized by the core"): the two halves form check 14.

#### Scenario: declared agent (20, 27)
- **GIVEN** `.org/agents.yaml` maps `brain-reader@acme-ci.iam.gserviceaccount.com` to `agent-brain`
- **WHEN** the agent presents a token of this service account, with recipient `https://git.acme.test`, to `git clone`
- **THEN** the clone succeeds with the identity `agent-brain`

#### Scenario: undeclared service account or Gmail account (4, 15)
- **GIVEN** the configured issuer is Google
- **WHEN** a token without `hd` is presented for `intrus@autre.iam.gserviceaccount.com` or for `mallory@gmail.com`
- **THEN** it is refused with HTTP 401: the first by the core (undeclared account), the second by the `oidc` provider

#### Scenario: personal account declared as an agent by mistake
- **GIVEN** the configured issuer is Google and `.org/agents.yaml` maps `robot@gmail.com` to `agent-robot` (the file is valid)
- **WHEN** a token of `robot@gmail.com` is presented
- **THEN** it is refused with HTTP 401, since an agent must be a service account

### Requirement: Token of an agent (oidc provider)
The documentation SHALL say how an agent obtains an accepted token: an identity token of its service account, with recipient `PUBLIC_URL`, which contains the email (at Google, the email is only included on request). Limit: the documented means are only verified with the fake provider of the `tests/idp/` suite, not with the real Google.

#### Scenario: documented means
- **WHEN** one reads the documentation intended for agents
- **THEN** it gives `gcloud auth print-identity-token --audiences=https://git.acme.test --include-email` (Google's command-line tool)
- **AND** for a program that runs on a Google machine, the call to the metadata server (local service that issues the machine's tokens) with `audience=https://git.acme.test&format=full`

#### Scenario: token without email refused
- **GIVEN** a declared agent requests its token without `--include-email`
- **WHEN** it presents it to `git clone`
- **THEN** it is refused with HTTP 401 (check 12), and the documentation indicates the missing option

### Requirement: Recognition of a person (oidc provider)
If `hd` is present, `hd` in lowercase MUST be equal to `ORG_DOMAIN` (check 15) and the domain of the email MUST be equal to `ORG_DOMAIN` (check 16). The returned identifier SHALL be the part of the email before `@`, in lowercase; it MUST match the regular expression `^[a-z0-9][a-z0-9._-]*$` (lowercase letter or digit at the start, then lowercase letters, digits, dots, hyphens or underscores: `alice` valid, `élodie` invalid) and MUST NOT start with `agent-` (check 17).

#### Scenario: valid identity (1, 2)
- **WHEN** alice presents a token whose `email` is `Alice@acme.test` and `hd` is `acme.test`
- **THEN** her identity is the human `alice`

#### Scenario: foreign or secondary domain (3, 7)
- **WHEN** a token whose `hd` is `evil.test`, or whose `hd` is `acme.test` but the email `alice@acme-labs.test`, is presented
- **THEN** it is refused with HTTP 401

#### Scenario: human with a name reserved to agents
- **WHEN** `agent-brain@acme.test`, a human Workspace account, presents a valid token
- **THEN** it is refused with HTTP 401, so that no human can take the identity of an agent

### Requirement: Sign-in page (oidc provider)
With the `oidc` provider, `GET /` SHALL send a person who is not signed in to the provider through the "authorization code with PKCE" flow. On the return, the gateway MUST check `state`, exchange the code with the PKCE verifier, check the token, then display the identifier, the expiry time, the token and the clone command, with `Cache-Control: no-store, private` (neither the browser nor an intermediary keeps the page; `image-deployable` capability).

#### Scenario: successful sign-in (1)
- **GIVEN** alice opens `https://git.acme.test/` and signs in with her account `alice@acme.test`
- **WHEN** Google sends her back to `https://git.acme.test/auth/callback`
- **THEN** the page displays `alice`, the expiry time, her token and `git clone https://git.acme.test/company-brain.git`, with the instruction to paste the token as the password
- **AND** the sign-in cookie is deleted

#### Scenario: different state
- **WHEN** the sign-in return carries a `state` different from the one in the cookie, or arrives without a cookie
- **THEN** the page answers HTTP 400 `connexion refusée : state différent` ("sign-in refused: different state") and does not exchange the code

### Requirement: Sign-in cookie (oidc provider)
The three random values of a sign-in MUST be kept in a single cookie: `state`, `nonce` and the PKCE verifier. This cookie MUST carry the `__Host-` prefix, the attributes `HttpOnly`, `Secure` and `SameSite=Lax`, and a lifetime of 10 min. It MUST be deleted on the sign-in return, successful or not. The gateway keeps no other trace of the sign-in.

#### Scenario: cookie set on departure to Google
- **WHEN** alice opens `https://git.acme.test/`
- **THEN** the response sets a cookie `__Host-…` `HttpOnly`, `Secure`, `SameSite=Lax`, of 10 min, which contains `state`, `nonce` and the verifier, then sends her to Google

### Requirement: Non-revocable token and manual renewal (oidc provider)
An accepted token SHALL remain accepted until its expiry (at most 1 h), even if the person leaves the organization in the meantime, since the gateway keeps no state. After expiry, the person MUST go through the sign-in page again; the permissions, for their part, are recomputed at each Git operation. Assumption, outside the product's control: an account suspended at Google can no longer obtain a new token.

#### Scenario: departure during the validity of the token
- **GIVEN** julien's Google account is suspended at 10:00, while his token expires at 10:40
- **WHEN** julien runs `git pull` at 10:20
- **THEN** the operation is accepted with his current permissions
- **AND** at 10:42 this same token is refused with HTTP 401
