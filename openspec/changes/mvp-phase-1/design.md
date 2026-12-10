# Design — git-acl MVP phase 1

The normative requirements are in `specs/*/spec.md`. This document explains the choices, ties each one to the open decisions of `docs/decisions-a-trancher.md`, and lists what remains to be proven.

Vocabulary used here: the **upstream repository** is the GitHub repository that is authoritative. **josh-proxy** is the server of the josh project (https://github.com/josh-project/josh) that computes on the fly a filtered version of a Git repository; `josh-core` is the library that contains this computation. A **filter** is the expression that tells josh what to keep. The **view** of an identity is the filtered repository it receives. The **permissions state** of a commit is the content of its permission files (`.org/` and the `.permissions`). A **closed folder** is a folder whose `.permissions` contains `inherit: false`. A **Git operation** is a complete `clone`, `fetch` or `push`. The **service token** (or upstream token) is the token that gives the gateway access to the GitHub repository. The **identity building block** is the part of the gateway that says who made a request, from the token received from `git`; a **provider** is an implementation of it, chosen by configuration: `oidc`, where the token is an **identity token** (proof signed by Google of who the person is), and `dev`, where the token is simply the identifier (`identite` capability, section 3). The **core** is all the rest of the gateway: permissions, filtered view, push check. The **CLI** (*command-line interface*) is the command-line tool on the person's workstation. **MVP**: minimum viable product. Cloud Run and Fly are platforms that host containers and stop them when they are not in use. The **digest** of an image is its fingerprint, which designates an exact version. HTTP codes cited: 401 unauthenticated, 403 forbidden, 404 not found, 503 service unavailable.

## 1. Context

- The design (`README.md`, `docs/`) targets three phases: sharing per folder and per file, pull requests, large files. It relies on embedded `josh-core` and on a filter syntax never tried.
- The `tests/phase0/` suite (josh-proxy `r26.08.28`, 22 scenarios) established what josh really does: real filter syntax, leak of hidden objects in the shipped version, push outside the view silently ignored, limits (mixed commit, non-linear history, revocation). Scenarios 16 to 22 added:
  - **16**: josh advertises and serves through a view **all** the branches and tags; a branch created before a cut in time and not merged escapes it (leak); the address `…@refs/heads/main…` limits reading to `main` but not writing; a push to another branch is accepted.
  - **17**: with an exclusion written with a trailing slash (`:exclude[::rh/direction/]`), a pushed file named `rh/direction` **overwrites the hidden folder** in the upstream repository; without a trailing slash, same view and push ignored; different case: distinct folder; symbolic link transmitted; submodule silently ignored.
  - **18**: the pinned address `…@<40-character upstream commit>…` serves the view of a specific commit, and a push through this address is refused if `main` moved; it is the means to tie reading and writing to the computation of the permissions. **Flaw**: the push option `-o force` forces the write into the upstream repository and erases hidden commits.
  - **19**: beyond 32 pack files, every push fails, **but the push declared as failed is written**; a live repack command repairs it without changing the views.
  - **20**: the forms of 14 and 15 written with the hidden paths without a trailing slash give the same views and the same commit identifiers, do not exclude a neighbor with a close name (`rh/direction-publique/`) and let pushes through; but a file pushed with the name of a folder overwrites the hidden content it contains if this folder is written with a trailing slash in an exclusion (also in the nested forms of 15) or without a trailing slash in an inclusion that contains an exclusion. The pinned address combined with `:rev` gives the same identifiers as the unpinned view, fast-forwards, accepts a push if `main` did not move and refuses it otherwise.
  - **21**: a file moved by a rename alone into a closed folder, at commit C, disappears with all its old versions from the view of whoever does not read the destination, with `:rev(<C:exclude[…,::old/path],_:…)`; a file recreated later at the same path stays visible; push accepted through this view; a copy made before C receives a forced update; combination with another grant verified, **bounds in history order, otherwise a leak**; two moves in two commits; moved folder masked file by file from the output of the detection command, a file deleted from the folder before the move staying visible with its history; agent view composed of several folders with old paths masked; a `git mv` pushed through josh arrives in the upstream repository as an exact rename, without any other change; a bound and an exclusion added for an internal reorganization of a hidden folder do not change the head identifier of the view; the exact-rename detection command takes on the order of a hundredth of a second (0.006 to 0.012 s measured) on a repository of 47 MiB (about 50 MB) and 252 commits (order of magnitude, local machine).
  - **22**: restricting a folder present since the first commit makes every existing copy download again almost all of its new view, as much as a fresh clone (43 MiB, i.e. about 45 MB, on a repository of 47 MiB, i.e. about 50 MB, when the hidden folder carries 10% of the content); realignment and cleanup of the copies verified (section 7, "Known limits").
- The `tests/idp/` suite (29 green cases) fixed identity verification without secret or state; it is the suite of the `oidc` provider.
- **Étienne's gateway (12/9/2026)**: a first gateway in Rust exists in `server/` (plan: `docs/plan-passerelle-fetch.md`). It serves `clone` and `fetch` through josh-proxy and refuses every push (HTTP 403). The end-to-end suite `tests/e2e/` runs it as is in front of hardened josh-proxy `r26.08.28` and a local upstream Git server: 10 scenarios, 54 properties promised by the plan all held, 22 observations, 12 gaps with this specification (section "Gaps observed between `server/` and this specification"). The same suite contains explorations of josh (`tests/e2e/explorations.sh`, questions a to f) which served decision D35.
- **Decision of Antoine and Étienne of 12/9/2026 (D35)**: the gateway reads the permission files through josh-proxy, builds the filter, then queries josh-proxy again with this filter; no other source.
- **Architecture discussion of 12/9/2026** (reported by Antoine): three building blocks, proxy, identity building block and CLI; identity becomes an interchangeable building block from the start, whose first implementation is the `dev` provider (the token is the identifier); the first thing to build is the CLI with this provider (section 3, "Three building blocks"; D31 to D34; `cli` capability, proposed; `tasks.md`, step E).
- Remains to be built and proven: in reading, the two passes on the same commit, the cut in time and the advertisement of `main` alone (the gateway of `server/` does not do them yet); the gateway that receives the push, checks it, then forwards it to josh through the pinned address (task 1). On josh alone, the pinned address also works through a view cut in time (scenario 20).

## 2. Goals and non-goals

**Goals**
1. A filtered view that is safe for reading: no object of a hidden path, nothing prior to the grant of a right.
2. A checked push: explicit refusal, all or nothing, with the same code and the same message for any unauthorized write, which say neither the role nor whether the path exists (limit: whoever writes in a folder can test whether a hidden name exists there, section 7).
3. A short permissions format, without any option accepted then ignored.
4. A single image, without state, configurable through environment variables.

**Non-goals**: see the "Out of MVP scope" table of `proposal.md`. In particular: no per-file permissions, no pull requests, no web interface beyond the sign-in page, no embedded `josh-core`, no erasure of already cloned content.

## 3. Architecture

### Three building blocks (discussion of 12/9/2026)

**Agreed by the discussion of 12/9/2026**: the product consists of three building blocks.

1. **The proxy**: the git-acl gateway, a program that runs on the organization's server (the container of the image), receives the requests of `git` and relays them to GitHub through josh-proxy. Language: **Rust mentioned in the discussion of 12/9/2026, to be confirmed** (question T2, not closed).
2. **The identity building block**: called by the proxy on each Git request, with the received token; it answers who made the request, or refuses. It is interchangeable from the start (D31): the open source version must leave the choice of the identity provider, Google sign-in to begin with (the token is validated with Google), Clerk (a managed identity service) or others, or a verification written by whoever deploys.
3. **The CLI**: command-line tool on the workstation of the person or of the agent, inspired by `gh` (GitHub's tool); it signs in to a gateway designated by its domain, then provides the token to `git`.

**Who calls whom**: `git`, helped by the CLI, sends the token to the proxy; the proxy has the identity established by the identity building block, looks in the repository whether this identity has the right (core), then makes the request to GitHub through josh-proxy. The CLI only talks to the gateway (and, with `oidc`, to the identity provider to obtain a token), never to GitHub.

**Interface of the building block — agreed by the discussion of 12/9/2026** (`identite` capability, requirements "Identity building block interface" and "Shape of the returned identity"): "take this token and tell me who made the request". Input: the token received from `git`. Output, **specified by this proposal (D34)**: a typed identity ("person" with its identifier, "agent designated by its email", "agent designated by its identifier `agent-…`"), a refusal, which gives HTTP 401, or "unavailable", which gives HTTP 503. The rest of the product only depends on the returned identity and never reads the token. The technical form of the interface was not settled in the discussion: question T10 (section 12).

**Why a third answer "unavailable" (D34)**: if the identity provider is down (public keys address unreachable, external service stopped), answering 401 would make `git` conclude to an authentication failure; `git` then asks the credential helper to erase the stored token, though valid, and the person must sign in again although nothing changed. With 503 (service unavailable), `git` displays a server error and keeps the token. The building block only returns "unavailable" if it cannot decide without the service; a token it can refuse on its own (malformed, expired, signed by a known key but invalid) stays a refusal. Never a fallback to another provider.

**Why a typed answer (D34)**: without a type, the core looked for an "agent account" answer both among the emails (keys of `.org/agents.yaml`) and among the identifiers (values). With an issuer other than Google, which does not check the `.gserviceaccount.com` suffix, a token whose `email` field were `agent-brain` would have made its bearer pass for the agent `agent-brain` without owning the declared email. From now on: the `oidc` provider only returns agents designated by their email, which must contain exactly one `@`; only `dev` returns an agent designated by its identifier; the core only looks for an email among the keys and for an identifier among the values.

**Boundary between the building block and the core — choice of this proposal (D33)**:

| Identity building block | Core |
|---|---|
| read and verify the token (for `oidc`: checks 1 to 17, except the declaration of the agent) | extract the token from the HTTP Basic password (check 18) and answer 401 |
| return a typed identity (person, agent designated by its email, agent designated by its identifier), a refusal, or "unavailable" if a service it depends on does not answer | check the type and shape of the answer; look up an agent in `.org/agents.yaml` at the head read by the request, an email among the keys only, an identifier among the values only (second half of check 14); answer 401 or 503 |
| nothing about permissions, nothing about the repository | `@all`, groups, super-admins, permissions, view, push check, log |

Reasons: `.org/agents.yaml` is in the repository and is read at the head of each request (D25); a building block that does not read the repository can later become an external service (T10, option 2) without receiving anything other than the token; the same agents table applies to all providers. What is specific to Google (agent = `.gserviceaccount.com` account) stays in the `oidc` provider.

**MVP providers** (principle of two providers agreed by the discussion of 12/9/2026; names `oidc` and `dev`, variable `IDENTITY_PROVIDER` and safeguards proposed, D32):

- **`oidc`** (default): the behavior specified so far, Google Workspace identity token and 18 checks, sign-in page, variables `OIDC_*`, `PUBLIC_URL`, `ORG_DOMAIN`. Suite: `tests/idp/`.
- **`dev`**: the "identity function" of the discussion: the token *is* the identifier (`alice` instead of the signed token), accepted only if it respects the identifier format (`^[a-z0-9][a-z0-9._-]*$`); an `agent-…` token is an agent account, subject to its declaration in `.org/agents.yaml` as with `oidc`. Used for development, local demonstrations and to build the CLI first. Variables: `UPSTREAM_REPO_URL` and `UPSTREAM_TOKEN` only. **Any `OIDC_*` variable present stops the startup** with a clear message (choice of the orchestrator of 12/9/2026, to be reported to Antoine): an `oidc` configuration always contains `OIDC_CLIENT_ID` and `OIDC_CLIENT_SECRET`, so this is the safeguard against a production configuration switched to `dev` by mistake. `PUBLIC_URL` and `ORG_DOMAIN` stay ignored with a warning: they do not betray a production configuration on their own, and the check on `OIDC_*` suffices to catch this case. `ORG_DOMAIN` is of no use in `dev`, and `@all` there designates any person returned by the building block. No sign-in page (`GET /` and `/auth/callback` answer 404).
- **Safeguards of `dev`** (requirements of the `identite` capability), because it is a switch that lets anyone impersonate anyone: never chosen by default nor as a fallback; chosen only by the exact value `IDENTITY_PROVIDER=dev`; warning written at startup and `fournisseur` field set to `dev` on each log line; stop at startup if an `OIDC_*` variable is present; documentation that forbids exposing it to an uncontrolled network or plugging it into a repository that contains real or sensitive data (a test repository, including on GitHub, is a normal development use). Additional proposal, not retained as a requirement: question T11.

### The CLI (principle agreed on 12/9/2026, proposed scope, `cli` capability)

**What the specification already said on the client side**: no CLI. The person obtains their token on the gateway's sign-in page and pastes it as the password of `git` (`identite` capability, "Sign-in page", "Token presented by git"); an agent obtains its own through `gcloud` or the metadata server ("Token of an agent"); the git credential helper (*credential helper*: program that `git` calls to obtain user name and password instead of asking for them) was outside the MVP, "first follow-up" (`proposal.md`). The `tests/idp/` suite already provides the token to `git` through a credential helper written in one line; the name `gitacl-cli` that appears there is an **OAuth client** (application declared at Google, of the "desktop application" type), not a CLI, and the MVP no longer accepts it as a recipient (task 5.6). The `cli` capability, **proposed**, now sets five minimal requirements, limited to what is agreed or necessary for security: sign-in to a gateway designated by its address; sign-in in `dev` mode without an identity provider; token provided to `git` for the single recorded gateway; sign-out and erasure of the token on a 401 refusal, never on a 503; "who am I". The rest of this section is the explanation.

**Role**: sign in to a gateway designated by its domain, in the manner of `gh auth login --hostname`, then provide the token to `git` through git's standard credential helper mechanism, for the address of this gateway only.

**Proposed minimal commands** (names to be confirmed):
- `gitacl login <domain>`: sign-in; records the token for this domain and declares the CLI as git's credential helper for `https://<domain>`;
- `gitacl logout <domain>`: sign-out; erases the recorded token (the CLI also erases it when `git` asks it to after a 401 refusal, never after a 503);
- `gitacl whoami <domain>`: "who am I"; displays the identity known for this domain;
- `gitacl credential get|store|erase`: called by `git`, never by hand; only returns the token for the exact address of the recorded gateway.

These names are proposed; the product name GitFacet, retained on 12/9/2026 (`docs/naming.md`, arrived on `main`), could change the name of the command.

**With `dev`**, signing in asks for the chosen identifier and simply records it as the token; `whoami` displays it. No `--as alice` option: the discussion retained that the token be the identifier, on the server side, rather than such an option. Advantage (analysis of this proposal): the whole core goes through the same interface as in production.

**With `oidc`**, open (question T12): how the CLI obtains a token (gateway sign-in page and copy-paste, or browser sign-in driven by the CLI, which would require a second accepted recipient), how it renews it every hour, where it keeps it (protected file or system keychain), and whether `whoami` queries the gateway (no address planned for that in the MVP) or only reads the recorded token. Open too, whatever the provider: where the CLI keeps the token, how it knows that a gateway is in `dev` (option of the command or answer of the gateway), and whether an `http` address is accepted for a local `dev` instance.

### A single generic OpenID Connect provider for several providers (proposed, outside the MVP, to be verified)

The discussion cites several providers; "we support seven" is a phrase from the discussion, reported as is, not a count (six are named here). Google, Clerk, Auth0, Okta, Microsoft Entra and Keycloak would publish, according to the same OpenID Connect standard, a discovery document (`/.well-known/openid-configuration`) and public keys; **to be verified for each**. A single `oidc` provider could then cover them, provided what is specific to Google in the 18 checks is made configurable. **Evolution, not MVP** (task 5.9). Points to verify before any announcement: Microsoft Entra, in "multiple organizations" mode, would advertise a templated issuer (an address that contains `{tenantid}`, replaced in each token by the person's organization), which could make check 2 (advertised issuer equal to the configured issuer) and check 6 fail as is; whether Clerk issues an identity token usable this way is to be verified in its documentation (task 5.10): nothing is asserted here about what Clerk or the others issue.

| Check | What is specific to Google | To be parameterized |
|---|---|---|
| 4 (algorithm) | RS256 only | list of allowed asymmetric algorithms, never `none` nor HMAC |
| 6 (issuer) | `accounts.google.com` without https accepted if the issuer is Google | nothing: this exception stays specific to Google |
| 7 (audience) | agent token with audience `PUBLIC_URL` (form of `gcloud --audiences`) | expected audience of program tokens |
| 10 (lifetime) | 3600 s at most, lifetime of Google's tokens | maximum lifetime |
| 12, 13 (email) | email present, `email_verified` as a boolean or as the string `"true"` | field that carries the identifier (email or other), and its proof of verification |
| 14 (agent) | `hd` absent = program account; email in `.gserviceaccount.com`; token obtained through `gcloud` or the metadata server | how the provider distinguishes a program from a person, and which suffix or field proves it |
| 15 (organization) | `hd`, Google Workspace domain signed by Google | field that carries the organization, if it exists; failing that, the domain of the email alone, a weaker guarantee |
| 16, 17 (identifier) | identifier = part of the email before `@`, domain `ORG_DOMAIN` | rule to go from the chosen field to the identifier |
| configuration | default `OIDC_ISSUER=https://accounts.google.com`; Google web OAuth client | no default, mandatory issuer |

Checks 1, 2, 3, 5, 8, 9 and 11 come from the standard and do not change; check 18 is done by the core.

### Flow of a request

```text
 Workstation or sandbox              git-acl container (one image, without state)              GitHub
 ───────────────────                 ───────────────────────────────────────────────           ──────────────
 git clone/fetch/pull ──HTTPS──▶  PORT  ┌───────────────────────────────────────────┐
 git push            ──(token as      │ git-acl gateway (only exposed port)          │
                       password)      │  1. identity building block: who is it? ─────┼──▶ Google (oidc provider)
 browser ─────────── GET / ─────────▶ │  2. reads through josh the head H of main,   │
   (sign-in page)                    │     then (pass 1) the permissions states at H│
                                      │  3. computes the person's filter for H       │
                                      │  4a. read (pass 2): serves through josh the  │
                                      │      view of H, advertises main and HEAD only│
                                      │  4b. push: receives into /tmp, checks,       │
                                      │      writes with H as parent, else nothing   │
                                      │  5. maintains josh's internal repository     │
                                      └──────────────┬───────────────────────────────┘
                                                     │ http://127.0.0.1 + filter
                                                     │ (permissions filter in pass 1)
                                                     │ + service token
                                      ┌──────────────▼───────────────────────────────┐
                                      │ josh-proxy r26.08.28 (unmodified,            │
                                      │ 3 hardened settings, local only)             ├─────▶ upstream repository
                                      └──────────────────────────────────────────────┘        (main)
                                      /tmp: josh's cache and temporary repositories, lost on restart
```

The gateway never reads the upstream repository itself: everything it knows about the repository (head, permission files, served content) comes to it from josh-proxy (D35, "Reading the permissions through josh" below).

**Read**: the gateway authenticates, reads through josh the head H of `main` (original identifier), reads through josh the permissions states at H (pass 1), computes the filter for H (section 7), checks that the history is linear since the oldest bound of the filter (period start or retained move), then relays the operation to the address pinned on H, `http://127.0.0.1:<port>/<repository>.git@<H><filter>.git`, with the service token (pass 2). This address serves the view of H even if `main` advanced, and only advertises `HEAD` and `refs/heads/_<H>` (scenario 18): reading is therefore in fact limited to a single commit of `main`. The gateway builds itself the list of references advertised to the client (`HEAD` and `refs/heads/main` only, with the identifier of the view of H) instead of relaying josh's, and refuses any request for another reference. The ordinary address, for its part, would serve all the branches and tags of the upstream repository, and an unmerged branch escapes the cut in time (scenario 16). The client never chooses the filter (scenario 10).

**One request, one head**: a clone or a fetch makes several HTTP requests (advertisement of the references, then request for the objects), and the gateway keeps nothing between them. Each request therefore reads the head of `main` again and computes on it; if the head changed between two requests of the same operation, the request that no longer matches is refused and the client starts again. On a very active repository, a clone can thus fail occasionally (measurement: task 6.6).

### Reading the permissions through josh, in two passes (D35)

**Decided by Antoine and Étienne on 12/9/2026.** The gateway first queries josh-proxy to obtain the permission files, builds the filter from there, then queries josh-proxy again with this filter. No other source: neither GitHub's programming interface, nor a Git copy of the upstream repository kept by the gateway. What the gateway keeps in memory or on disk (for example the local rules repository of `server/`) only contains what josh returned to it.

Sequence for a request, in the form the specification requires (addresses relative to josh, `<H>` in 40 characters):

1. **Head**: the gateway reads the original identifier H of `refs/heads/main`, through the address without a filter (`git ls-remote …/<repository>.git`) or through josh's query interface (`{ rev(at:"refs/heads/main") { hash } }`).
2. **Pass 1, permissions**: it reads the permission files of H at the pinned address `…/<repository>.git@<H>:[::.org/,::**/.permissions].git` (or `:[::**/.permissions,::.org/]`, same content; it is the form of `server/`). For the permissions history needed by the cut in time (section 7), the query interface returns in a single request each permissions state with the original commit identifier (`rev(original:true)`).
3. **Filter**: computed for H (section 7). A permission file invalid at H gives HTTP 503, never the old rules (`format-permissions` capability, "Invalid permission files at the head of main").
4. **Pass 2, view**: the request of `git` is relayed to `…/<repository>.git@<H><filter>.git/…` (D20); the gateway advertises `HEAD` and `refs/heads/main` instead of `refs/heads/_<H>`.

**Verified by the explorations of `tests/e2e/explorations.sh`** (hardened josh-proxy `r26.08.28`, without a gateway):

| Question | Finding | Exploration |
|---|---|---|
| Head of `main` with its original identifier | `git ls-remote` without a filter, or `{ rev(at:"refs/heads/main") { hash } }`: upstream identifier | a |
| Filter that only keeps the permission files | `:[::.org/,::**/.permissions]`; `::**/` takes all depths, root included; also works on the pinned address `@<H>`; small (22 objects, 2 KB on the small repository) | b |
| What the query interface (`/~/graphql/<repository>`) reads | text of a file at a revision, with or without a filter; list of files; history with original identifiers (`limit` mandatory, otherwise a single entry); modified files (a rename there is a deletion and an addition of the same content); `rev(at:"<commit>")` fails on a commit that josh has not seen yet, `at:"refs/heads/main"` works | c |
| Freshness | each request to the query interface and each advertisement of the references (`info/refs`) makes josh read the upstream again, without a minimum interval; nothing without a request; a commit written in the upstream is seen at the following request | d |
| Permissions history with original identifiers | one request: `rev(at:"refs/heads/main") { rev(filter:":[::.org/,::**/.permissions]") { history(limit:N) { rev(original:true){hash parents{hash}} files{path text} } } }`; identifiers identical to `git log -- .org .permissions '*.permissions'` in the upstream | e |
| Cost of pass 1 | query interface: 64 ms cold then 28 ms (small repository), 420 ms then 30 ms (repository inflated with 250 commits); clone of the permissions view 0.11 to 0.18 s; fetch without change 0.05 s | f |

**What the decision requires to stay safe**:
- **The two passes on the same commit.** josh reads the upstream again at each request (exploration d): two unpinned passes read two different states if `main` moves between them. The suite reproduced it with the gateway of `server/`, which in addition keeps the rules for 5 s: a commit that adds a file and restricts its folder is served with the old rules (e2e scenario 08). The two passes MUST therefore target the address pinned on the same head H, read only once per request; a rules cache is only allowed if stored by H (`resolution-droits` capability, "Permissions cache indexed by the head").
- **Invalid permission file ⇒ refusal (503)**, never the last valid rules: otherwise a restriction made in the same commit as an error does not apply (e2e scenario 03).
- **Hardened josh-proxy** (D3) in every documented way of launching it: without the three `uploadpack.*` settings, a hidden object is served by its identifier through the gateway (e2e scenario 09).

**What remains open** (not settled by the decision):
- through which josh channel to read pass 1: Git fetch of the permissions view pinned on H (current form of `server/`, without pinning) or query interface (the only one to return the history with the original identifiers in one request);
- how to detect moved files (section 7) without an own copy: through the modified files of the query interface (same content deleted and added in a commit, exploration c), or through the command `git log … --find-renames=100%` run on a full view fetched through josh; neither is tried yet, and the equivalence with the command of section 7 (first parent, matching of files with the same content) remains to be verified;
- `rev(at:"<H>")` fails on a commit that josh has not seen yet (exploration c): the head must be read through josh before being reused, which the order above respects.

**Responses never cached**: the same address returns a different content depending on the person; every response therefore carries `Cache-Control: no-store, private` (no browser or intermediary keeps it) and `Vary: Authorization` (the response depends on the sent credentials). Served addresses: sign-in page `/` and sign-in return `/auth/callback` (`oidc` provider only), check endpoints `/healthz` and `/ready` (response code only, detail in the log, because they are public), and the three Git addresses of the repository; any other address receives 404.

**Hardened josh-proxy**: three Git settings (`uploadpack.allowAnySHA1InWant`, `allowReachableSHA1InWant`, `allowTipSHA1InWant`) are set back to false through environment variables at josh's launch; without that, it gives any hidden object requested by its identifier (scenario 12).

**Push** (means established at the josh level; assembly in the gateway to be built and proven, task 1):
1. The gateway refuses a push that carries options (`-o …`): it does not advertise this possibility to the client and never forwards any to josh, which executes `-o force` (forced write that erases hidden commits) and `-o base=…` (branch creation) (scenarios 16 and 18).
2. It reads the head H (base commit) and prepares a temporary repository that contains the person's view for H. This repository is specific to the push (separate folder, accessible only to the gateway process, no object shared with another push) and deleted at the end whatever the result. On Cloud Run, `/tmp` is in memory: each temporary repository consumes the instance's memory. Since a push can reach 2 GiB, GitHub's limit (D26), the memory and temporary folder of the instance must be sized to receive it (task 7.7, deployment prerequisite no. 7).
3. It runs `git receive-pack` there (the Git program that receives a push) with a preliminary check (`pre-receive`) that applies the `controle-push` capability to each new commit: only `refs/heads/main` is accepted (josh would accept another branch, scenario 16), and a pushed path that is, contains or is contained in a hidden path is refused (josh can overwrite a hidden folder, scenario 17).
4. If everything passes, it pushes the commits to `refs/heads/main` of josh through the address pinned on H: josh writes them with H as parent, and refuses if `main` moved since H, whether the added commit is visible or hidden (scenario 18). Fallback if this assembly fails: obtain from josh the rebuilt upstream commits and push them itself to GitHub with a guard on the head.
5. It reads back the head of `main` of the upstream repository to determine the result announced to the client: josh can declare as failed a push that it wrote (scenario 19).
6. The filters used never move the paths: the paths of the view are the real paths, the check can be done on the view.

**Size of a push** (D26): the gateway counts the bytes of the pack during reception and stores none beyond 2 GiB (requirement of the `controle-push` capability). **Goal**, not yet a requirement for lack of proof: refuse as early as possible, as soon as the size announced by the request exceeds the threshold, or as soon as the threshold is crossed, without waiting for the end of the reception. It remains to verify that `git push` then displays the refusal message instead of a cut connection (task 7.7). The threshold applies to the pack received from the client; josh rebuilds the commits before sending them to GitHub, whose measurement can therefore differ slightly: near the threshold, GitHub can still refuse, and the person then receives the `amont` refusal (task 7.8).

**Maintenance of josh**: josh-proxy `r26.08.28` adds one pack file per clone and two per push in its internal repository; beyond 32, every push fails (the 17th push after an empty start, at 34 packs), and josh's `--gc` option only repacks at startup then every 60 minutes (scenario 19). The gateway runs from 20 packs, with a margin below the limit, as josh's user and under a lock that prevents it from coinciding with the forwarding of a push, the command verified live (1 pack afterwards, same view identifiers, pushes restored, simultaneous clones without error). Live repacking is only proven during clones, not during pushes: hence the lock, and the test of simultaneous pushes (task 7.5).

```sh
GIT_ALTERNATE_OBJECT_DIRECTORIES=<josh folder>/mirror/objects \
  git -C <josh folder>/overlay repack -d -n -l --cruft --no-write-bitmap-index
```

The variable declares josh's mirror as an object store; without it, a repack during a request sometimes fails, without damage. **Forbidden**: `git repack -a -d` without `--cruft`, which deletes the objects of the internal repository (it has no branch) and makes it unusable. Restarting the container also repairs, but stopping the josh process alone stops the whole container of the josh image; it is not a means of maintenance.

## 4. Decisions made in this proposal

| # | Decision | Rejected alternative | Reason |
|---|---|---|---|
| D1 | josh-proxy as is in the image, behind the gateway | embed `josh-core` from the MVP | josh-proxy is proven by the `tests/phase0/` suite; `josh-core` remains the evolution (finer check) |
| D2 | The gateway receives and checks the push before writing it | let josh-proxy receive the push | josh-proxy has no check point before writing and silently ignores writes outside the view (scenario 05) |
| D3 | Three `uploadpack.*` settings forced to false | josh-proxy as shipped | as shipped, it gives any hidden object requested by its identifier (scenario 12) |
| D4 | Per-folder permissions only, `files:` refused | keep `files:` while fixing its flaws | decision no. 1, option A: cost and flaws documented; a subfolder with `inherit: false` hides even the name |
| D5 | Everything the MVP does not apply is refused at validation, including `push_mode` and `history_on_grant` whatever their value | accept the only value without effect | an admin must never believe protected what is not; a key without effect brings nothing (decisions no. 2 and no. 3) |
| D6 | Built-in `@all` = any human person of the domain — **validated, settled by Antoine on 12/9/2026** (former question T4) | keep `.org/groups/all.yaml` | a list to keep up to date as a duplicate of Google Workspace; a forgotten newcomer sees nothing. Accepted consequence: a newcomer sees the whole history of the folders open to `@all`; for a cut history, use an explicit group. **Annotation (interchangeable building block, D31)**: `@all` = any person recognized by the identity building block; with `oidc`, any person of the domain `ORG_DOMAIN`; with `dev`, hence anyone |
| D7 | Agents declared in `.org/agents.yaml`, identifier prefixed `agent-`, never covered by `@all` nor members of a group | environment variable (`tests/idp/` suite); agents in `@all` or in groups | the permissions stay in the repository, auditable; the prefix prevents a human from taking an agent's identity; an agent receives its rights explicitly, by its identifier. **Limit**: whoever can obtain a token for the service account becomes this agent; this control is done in Google Cloud, not in git-acl (deployment prerequisite, section 10) |
| D8 | `.org/` readable by any human person, by no agent, modifiable by the super-admins only; `owners` key of the groups refused | `.org/` governed by the root `.permissions`; group owners | a fixed rule prevents a root `.permissions` from exposing or hiding `.org/` by accident; without owners, a single write rule on `.org/` |
| D9 | A single push = a set of commits checked on the base commit, all or nothing | check commit by commit with partial write | no half-state in the upstream repository; one does not grant oneself a right to use it in the same push |
| D10 | Merge commits refused at push; read refused (503) if `main` contains some after a cut | accept merges | a branch merged after a grant shows its earlier content (scenario 06) |
| D11 | Commits whose paths do not have the same readers refused, without a bypass option; only exception, a commit made only of exact renames (D29) | bypass option of `docs/permissions-spec.md` | the message of a mixed commit is fully visible to all the readers of each path (scenario 03); the option was never defined |
| D12 | An invalid permissions state in the middle of the history is transparent: a path is read there if it is read in the previous and next valid states; without a previous valid state, no right. **Settled by Antoine on 12/9/2026** (former question T3): with D30, this case can no longer arise either through the gateway (the push check refuses any invalid permission file) or directly on GitHub; this rule stays as a second-line defense if an administrator lifts the branch rule | "invalid = no right" | a mistake made while the rule is lifted then fixed does not cut anyone's access; the history of `brain/` prior to the migration stays invisible |
| D13 | No automatic retry of a push refused by the upstream repository | short retry (3 to 5 attempts) of `docs/protocol.md` | concurrency not tested; the person runs `git pull --rebase` again |
| D14 | Browser sign-in without an own secret: `state`, `nonce` and PKCE verifier (secret value that protects the sign-in code) in a `__Host-`, `HttpOnly`, `Secure`, `SameSite=Lax` cookie of 10 min | session signed by a key of the gateway | no key to manage nor to rotate; several instances work without sharing |
| D15 | Log without file paths | log with paths | a file name can be confidential; the refusal code suffices for diagnosis |
| D16 | Visibility defined commit by commit (rule of section 7), on all the folders that carried a `.permissions` in the history | folders with their own permissions taken at the head only | otherwise deleting, renaming or opening a closed folder exposes its whole past |
| D17 | A single code (`non-autorise`) and a single message for any unauthorized write, which say neither the role nor whether the path exists; a single reason per path; the same-readers check only takes place if the push has no `non-autorise` refusal | distinct codes `hors-vue`, `write-requis`, `admin-requis`, `org` | the difference between "outside the view" and "write required" proved the existence of a hidden folder, like a `lecteurs-differents` reason added or not depending on the hidden path. Accepted limit: whoever writes in a folder can test whether a hidden name exists there (section 7) |
| D24 | Upstream refusal returned with a fixed message; the log only keeps the code | relay the text of josh or GitHub | this text can contain the filter, hence hidden names, or branch names |
| D25 | Permission decisions made per HTTP request, on the head read by this request; a request that no longer matches the head is refused | a single state for a whole Git operation | an operation makes several requests and the gateway keeps no state between them |
| D18 | Only the last period of uninterrupted access is shown | show all the access periods | direct consequence of D16; a clone of an earlier period can no longer fast-forward (scenario 13) |
| D19 | Fixed values: clock tolerance 60 s, maximum lifetime of a token 3600 s; no adjustable log level | tuning variables | less configuration to test |
| D20 | Read and write relayed to josh through the address pinned on the head H of the computation (`@<H>`) | ordinary address, with reading the head again and refusal if it moved | josh serves the view of H and refuses a push if `main` moved (scenario 18): the guard is done by josh, without a window between the check and the write; also verified with a cut in time (scenario 20) |
| D21 | A push that carries options (`-o …`) is **refused**, not stripped of its options: the gateway does not advertise this possibility, so `git` refuses itself before sending | remove the options and continue | an option accepted then ignored misleads the person (same principle as D5); josh executes `-o force` and `-o base` (scenarios 16, 18) |
| D22 | Result of the push determined by reading back the upstream head | rely on josh's return code | josh can declare as failed a push that it wrote (scenario 19) |
| D23 | A hidden path (the one an exclusion removes) is written without a trailing slash, a visible path (inclusion, re-inclusion) with one: `:exclude[::d]`, `:[::a/]:exclude[::a/d]`, `:exclude[:[::d]:exclude[::d/ouvert/]]` | trailing slash everywhere, or nowhere | same views and same identifiers in all cases (scenario 20), but josh accepts a file pushed with the name `d` and overwrites the hidden content of `d` if `d` carries a trailing slash in an exclusion (scenarios 17, 20) or if the inclusion that contains the exclusion does not carry one (`:[::a]:exclude[::a/d]`, scenario 20); the gateway refuses this file anyway (`controle-push` capability) |
| D26 | **Limits modeled on GitHub's — settled by Antoine on 12/9/2026** (former question T5). For the **content of the repository** (size of a file, size of a push), the gateway applies GitHub's refusal thresholds, neither stricter nor wider, checking them itself before any write, and adds no cap (neither number of folders with their own permissions, nor number of periods). There remains **a single own limit**, on the gateway's permissions configuration files: 64 KiB per permission file (D27); GitHub's warning thresholds and recommendations are not reproduced in the MVP. Detail: "Retained limits" table below | push of 50 MB, 100 folders with their own permissions for the whole life of the repository, 50 periods per person, values specific to the product | the gateway must not be more restrictive than GitHub; and without an own check, a file too big for GitHub would give the `amont` refusal, with its fixed message (D24), incomprehensible for the person |
| D27 | **Size of a permission file limited to 64 KiB — kept, settled by Antoine on 12/9/2026**. 1 KiB (kibibyte) = 1,024 bytes: 65,536 bytes at most per permission file (`.org/admins.yaml`, `.org/groups/<name>.yaml`, `.org/agents.yaml`, `.permissions`), `format` refusal beyond (`format-permissions` capability, requirement "Limited size of a permission file") | raise the bound to 1 MiB; remove any bound | these files are read again and parsed at each request, and their history is walked through to compute the views: the bound keeps this cost small and predictable. 64 KiB is largely enough (orders of magnitude below the "Retained limits" table) |
| D28 | **Old path of a moved file masked — settled by Antoine on 12/9/2026** (limit 2 of the review refused: "it must be removed"). If commit C moves P to Q by an exact rename, Q is not visible at C for an identity and P would be visible to it, by the permissions rule alone, in at least one period prior to C, then P is not visible in any commit of its view prior to C; in a chain, file by file (section 7). A move that masks nothing (P never readable before C) is not retained: neither bound nor excluded path | leave the old versions visible at the old path; retain any move to an invisible path | confidential content moved into a closed folder stayed readable by all its former readers; josh can mask it (scenario 21). Also retaining the moves that mask nothing would put a bound before the migration of an already used repository (503 refusal for everyone if a merge follows) and would lengthen the filter at each reorganization of a closed folder. Price: over-masking of an earlier file with the same name, history rewritten for the former readers (same nature as the restriction of a folder), longer filter for whoever read the moved file, disappearance that reveals that the file still exists (section 7, "Known limits") |
| D29 | A commit made **only** of exact renames passes the same-readers check if its destinations have the same readers among themselves and if the readers of each destination are included in those of its source (`controle-push` capability) | refuse any move across a readers boundary (rule D11 alone) | without this, the only way to move would be a deletion then an addition, which D28 does not detect; with D28, this commit is for each identity either whole or absent (verified: C absent from the view of whoever does not read the destination). Requiring destinations with the same readers prevents a person who reads a single destination from seeing the message that talks about the other |
| D30 | **Write on `main` reserved to the gateway — settled by Antoine on 12/9/2026** (limit 1 of the review and question T3: no commit without going through the gateway). GitHub branch rule active on `main`, whose only exemption is the identity with which the gateway writes in the upstream (section 10, prerequisite no. 1; `image-deployable` capability) | direct access kept for the super-admins and the integrations | GitHub.com does not run a custom check at the reception of a push; only a branch rule closes the door. Guarantee "except voluntary action of a repository administrator", observable afterwards but not preventable; the rules D12 and "Linear history required for the cut" stay as a second-line defense |
| D31 | **Identity as an interchangeable building block — agreed by the discussion of 12/9/2026**. A single question, "who made this request?"; input: the token received from `git`; output: an identity or a refusal (HTTP 401), completed by this proposal with a third answer "unavailable" (HTTP 503) and a type on the identity (D34). The core only depends on the returned identity and never reads the token (`identite` capability, section 3) | Google verification hard-wired in the gateway | the open source version must leave the choice of the identity provider (Google to begin with, Clerk or others, or a verification written by whoever deploys). Technical form not settled: question T10 |
| D32 | **`dev` provider, the token is the identifier — principle agreed by the discussion of 12/9/2026; name `dev`, variable `IDENTITY_PROVIDER` and safeguards proposed, to be confirmed**. **Amends the rule "no test mode in the product"** (set by `tests/idp/README.md` and the reference verifier): amended on 12/9/2026, following this discussion. What stays true: the `oidc` provider has no test mode, only the configuration changes between Google and the fake provider. What changes: the product has a second provider, `dev`, never chosen by default nor as a fallback, flagged at startup and in each log line (`identite` capability) | `--as alice` option on the CLI; keep "no test mode" and build first with Google | build the CLI first without depending on Google nor on a fake provider; with `dev`, the core is exercised through the same interface as with `oidc`. Risk: a switch that lets anyone impersonate anyone; countermeasures: safeguards and question T11 |
| D33 | **Boundary: the building block only says "who is it"**; everything that comes from the repository (`.org/agents.yaml`, groups, `@all`, super-admins) stays in the core — choice of this proposal | building block that also reads the agents table | the table is read at the head of each request (D25); a building block without access to the repository can become an external service (T10, option 2) without changing interface; a single agents table for all providers |
| D34 | **Typed answer and "unavailable" answer — choice of this proposal (review of 12/9/2026), to be confirmed**. The building block returns a typed identity (person; agent designated by its email, with exactly one `@`; agent designated by its identifier, returned by `dev` only), a refusal (HTTP 401) or "unavailable" (HTTP 503, without fallback). The core looks for an email among the keys of `.org/agents.yaml` only, for an identifier among the values only | two-answer interface without type (identity or refusal) | an outage of the provider gave 401 and made `git` erase a valid token; without a type, an email `agent-brain` from a non-Google issuer could take the identity of the agent `agent-brain` (section 3) |
| D35 | **Reading the permissions through josh, in two passes — decided by Antoine and Étienne on 12/9/2026**. The gateway first reads the permission files through josh-proxy (pass 1, filter that only keeps `.org/` and the `.permissions`), builds the person's filter, then queries josh-proxy again with this filter (pass 2). No other source. To stay safe: the two passes at the address pinned on the same head H, read once per request (D20, D25); permission file invalid at H ⇒ HTTP 503. Detail and explorations: section 3, "Reading the permissions through josh, in two passes" | GitHub's programming interface; Git copy of the upstream repository kept by the gateway | reasons not recorded by the co-authors; findings that support it: a single read source, already in place and hardened, without a second access to GitHub; josh reads the upstream again at each request and returns the head and the permissions history with the original identifiers (explorations a to e of `tests/e2e/explorations.sh`); it is the assembly of `server/` |

### Retained limits (D26)

Units of GitHub's documentation: 1 MiB (mebibyte) = 1,048,576 bytes; 1 GiB (gibibyte) = 1,024 MiB; 1 MB = 1,000,000 bytes. Survey of 12/9/2026. Unit of the own limit (D27): 1 KiB (kibibyte) = 1,024 bytes.

| Limit | Value at GitHub | Blocking at GitHub | Applied by the gateway | GitHub page |
|---|---|---|---|---|
| Size of a file | refusal beyond 100 MiB | yes | **yes**: code `fichier-trop-gros` | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github |
| Size of a file: warning | beyond 50 MiB | no (warning) | no | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github |
| Size of a Git object (file, folder listing, commit) | 1 MB recommended; refusal beyond 100 MB | yes beyond 100 MB | **yes for files** (threshold of 100 MiB of the large files page); a folder listing or a commit of this size is not checked: GitHub refuses it, hence the `amont` refusal | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Size of a push | 2 GiB ("2GB" on the limits page) | yes | **yes**: code `push-trop-gros` | https://docs.github.com/en/get-started/using-git/troubleshooting-the-2-gb-push-limit ; https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| File added through the browser | 25 MiB | yes, in the web interface only | not applicable (no web write interface) | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github |
| Size of the repository | less than 1 GB ideally, less than 5 GB strongly recommended; 10 GB on disk recommended at most | no | no | https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github ; https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Entries in a single folder | 3,000 | no | no | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Folder depth | 50 | no | no | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Number of branches | 5,000 | no | not applicable (`main` only) | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Push rate | 6 per minute and per repository | no | no | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Git read rate | 15 per second and per repository | no | no | https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits |
| Size of a permission file (own limit, D27) | no equivalent | not applicable | **yes**: 64 KiB (65,536 bytes), code `format` | not applicable |

The two GitHub pages do not use the same unit for the file (100 MiB, 100 MB) nor for the push (2 GiB, "2GB"): the gateway retains the value of the dedicated page (100 MiB, 2 GiB), to be confirmed on a GitHub test repository (task 7.8). Without an own cap, the number of folders with their own permissions and of periods is only bounded by what josh-proxy accepts: beyond that, the view of the concerned identity is unavailable (`vue-filtree` capability, requirement "View impossible to compute or serve"; measurement: task 6.7).

**Size of a permission file (D27)**. The permission files are read again and parsed at each request, and the history of their modifications is walked through to compute the views; a bound of 64 KiB guarantees that this cost stays small and predictable. Orders of magnitude, estimated from the examples of section 6 and which depend on the length of the identifiers: about 4,000 members per group (line `  - jean.dupont` of 16 bytes, one per member); about 2,900 identities named one by one in a `.permissions` (line `  "jean.dupont": write` of 23 bytes); on the order of 1,000 agents in `.org/agents.yaml` with a line like the one of the example (62 bytes, because each line carries the address of a service account), and rather 800 with longer addresses (80 bytes). The limit does not cap the number of people of the organization (`@all` is built in, the number of groups is free); the agents table is the only file where it caps a total.

## 5. The 8 open decisions

| No. | Question | Option retained here | Consequence |
|---|---|---|---|
| 1 | Keep `files:` from the MVP? | **A**: per folder only, `files:` refused | `brain/rh/grille-salaires.md` moves into `rh/direction/` with `inherit: false`; no more semantic diff of the `.permissions` nor "orphan entry" check |
| 2 | `push_mode: pr` in phase 1? | **A**, reinforced: the `push_mode` key is refused whatever its value, including in `.org/admins.yaml` | the files of `brain/` that contain it are fixed; every push goes directly to `main` |
| 3 | Does `inherit: false` reset `history_on_grant`? | **not applicable in the MVP**: the `history_on_grant` key is refused whatever its value | to be settled before phase 3; recommendation unchanged (option A) |
| 4 | Folder without a local admin? | **A**: allowed, the super-admins administer; at least one super-admin guaranteed by the format | same rule for every folder; no more "self-exclusion" check outside `.org/admins.yaml` |
| 5 | Format of the identities? | **B**: identifier = part of the email before `@`, single domain `ORG_DOMAIN`, lower case; agents through `.org/agents.yaml` | in line with the identity study; an external person or a second domain will require a `version: 3` format (option A kept as an open question). **Element added to the file on 12/9/2026** (architecture discussion, without settling): an open source tool that only handles the company's single sign-on (SSO, *single sign-on*: a single sign-in, the company's, opens all the tools) takes as member identifier the identifier this single sign-on gives it. With an interchangeable identity building block (D31), the shape of the returned identifier will depend on the provider |
| 6 | `web/`: one image or two services? | **A**: a single image; only web interface = sign-in page served by the gateway | `web/` (Next.js application, hosted on Vercel) outside the MVP; the public Vercel deployment is to be removed or protected: **Antoine's decision** |
| 7 | Duplicates `brain/` / `examples/`, `site/` / `web/`? | **A**: `brain/` only fixture, `examples/company-repo/` deleted; recommendation: delete `web/`, keep `site/` only if it is updated, otherwise delete it | a single source of examples; no more site in v1 format that contradicts the spec |
| 8 | Go on phase 0? | **Go MVP under the condition of task 1** (push assembly and guard on the head); josh and identity suites green | criterion relaxed compared to `docs/roadmap.md`: cold start on Cloud Run and concurrency measured during the MVP, without blocking |

## 6. File format: complete examples

Normative list of the fields, types, defaults and refusals: `format-permissions` capability. Here is `brain/` migrated to the MVP format. `brain/` is an example data set stored in this repository; the real upstream repository of the first deployment remains to be designated (question T6).

```yaml
# .org/admins.yaml               (push_mode removed)
version: 1
admins:
  - antoine
  - etienne
```

```yaml
# .org/groups/dev.yaml            (rh.yaml, rh-directors.yaml, managers.yaml: same shape; owners removed)
version: 1
members:
  - alice
  - bob
```

```yaml
# .org/agents.yaml                (new)
version: 1
agents:
  "brain-reader@acme-ci.iam.gserviceaccount.com": agent-brain
```

```yaml
# .permissions                    (root)
version: 2
grants:
  "@all": read
  "etienne": admin
```

```yaml
# company-brain/.permissions      (push_mode removed; "agent-brain": read added)
version: 2
grants:
  "@dev": write
  "agent-brain": read
```

```yaml
# dev/.permissions                (files: removed)
version: 2
grants:
  "@dev": write
  "alice": admin
```

```yaml
# rh/.permissions                 (files: removed; @managers loses its write on politique-rh.md)
version: 2
grants:
  "@all": read
  "@rh": write
  "@rh-directors": admin
```

```yaml
# rh/direction/.permissions       (new; grille-salaires.md moved here)
version: 2
inherit: false
grants:
  "@rh-directors": admin
```

`.org/groups/all.yaml` is deleted (`@all` is built in). `brain/company-brain/SKILL.md`, which cites `rh/grille-salaires.md` and `push_mode: pr`, is updated in the same commit.

## 7. Computing the filter

### Rule

A path is visible in a commit for an identity if and only if it has the right to read it in the permissions state of this commit **and** in all the following permissions states up to the head, **and** if it is not the old path of a file moved later to an invisible path (`vue-filtree` capability, requirements "Visibility rule" and "File moved to an invisible path"). `.org/` is apart: visible for a human starting from the first valid permissions state of the history (not before), never for an agent.

**Moved file (D28, settled by Antoine on 12/9/2026)**. A *move* is, in a commit of `main`, a file whose path changes without its content changing (exact rename). **A move from P to Q at commit C is only retained for an identity if (i) Q is not visible at commit C in its view, and (ii) P would be visible to it, by the permissions rule alone, in at least one period prior to C.** For a retained move, P is not visible in any commit prior to C in this view. A move that is not retained adds neither bound nor excluded path: excluding a path already invisible changes nothing in the view (verified: same head identifier with or without, scenario 21). This condition therefore changes no view: it only avoids useless bounds and exclusions, which matters for the length of the filter and for the requirement on merges, which starts from the oldest bound. The rule applies in a chain (P→Q then Q→R: if R is invisible at the commit of the second move and Q was readable before it, Q is masked before it, hence invisible at the commit of the first, hence P, if it was readable before the first, is masked before the first) and file by file. Consequences:
- **over-masking, accepted**: an unrelated file that existed earlier at the same path P is masked too before C;
- a file recreated at P after C is visible normally;
- a moved folder is handled file by file: a file deleted from the folder before the move was not moved, its past stays visible as for any deleted file;
- if the destination folder was open at the time of the move then is closed later, the visibility rule makes Q invisible at C, hence P is masked before C: closing a folder also masks the earlier life of the files that were moved into it;
- commit C itself, and the commits that only touched the moved file, disappear from the view of those who do not read the destination; a commit that also touched other visible files stays, with its original message (limit "Message of a commit that became mixed" below);
- **price for the existing copies**: a person who had already cloned receives a forced update, their history is rewritten starting from the first commit that touched the old path, and the old versions stay on their disk as long as they do not clean up (`git reset --hard origin/main`, `git reflog expire --expire=now --all`, `git gc --prune=now`). Same nature as the restriction of a folder (known limits below);
- a reorganization inside a folder that an identity does not read (P and Q both in this folder) is not retained for it: its filter and its view are unchanged;
- in an already used repository, a rename prior to the migration commit M is retained for nobody (no right before M): it adds no bound, and a merge prior to M does not trigger the 503 refusal of the requirement on merges.

**What is not a move** (not detected, observed on the suite, scenario 21): a rename with modification in the same commit; a deletion then an addition of the same content in two commits; a copy then the deletion of the original. These are a deletion and a creation: the history of a deleted file stays visible, as everywhere else. The documented gesture to remove a file from the view of those who do not read the destination is therefore: move it by a rename alone (`git mv`, without modifying it in the same commit), then modify it in a following commit. The push check accepts this rename alone (D29) and refuses the rename with modification across a readers boundary, with a message that gives this gesture. Residual limit to be accepted (section "Known limits").

**Detection of the moves**, deterministic, from the repository alone (the gateway has no state):

```sh
git log --first-parent --diff-filter=R --find-renames=100% --name-status --format='commit %H' main
```

One line `R100<tab>old<tab>new` per moved file, under the line `commit <identifier>` of the commit that moves it; a moved folder gives one line per file. Measurement: on the order of a hundredth of a second (0.006 to 0.012 s measured) on a repository of 47 MiB (about 50 MB) and 252 commits (scenario 21; order of magnitude, local machine). Files with the same content moved together are matched by identical name first, then in name order. The detection is insensitive to git's rename detection limit (setting `diff.renameLimit`, which does not target exact renames): 1,402 renames found whatever the value of the limit (review of 12/9/2026), same output with the value 1 on the suite (scenario 21). **The detection and the matching depend on the implementation of git**: the git version of the image is pinned (`image-deployable` capability, "Content of the image"), and an upgrade of git is an operation to be tested, because it can change the moves found, hence view identifiers (task 2.11). The filter only follows the ancestors of each bound: only the linear history counts after the oldest bound, which is the case since the gateway refuses merges on `main` (D10), the branch rule refuses them too (D30), and no bound falls before the migration commit (no right before it, hence no period start nor retained move): the merges of an already used repository, prior to the migration, do not count.

### Algorithm

1. **Permissions states**: `main` is followed through the first parent, from the root to the head H. Only the commits that modify `.org/` or a `.permissions` change the state. An invalid state is replaced by rule D12.
2. **Folders with their own permissions**: Z = all the folders that carry a `.permissions` in **at least one** state of the history, plus the root.
3. **Cells**: each path belongs to the deepest folder of Z that contains it; a cell is therefore a folder of Z minus its subfolders of Z. In a given state, the role is the same for all the paths of a cell (they have the same `.permissions` folders above them), which allows computing per cell only.
4. **Period start** of each cell: the oldest permissions commit G such that the cell is readable in all the states from G to H. Not readable at H: never visible. Readable since the first commit: no cut.
5. **Retained moves**: the moves are read through the command above and walked from the most recent to the oldest. A move from P to Q at commit C is retained for the identity if (i) Q is not visible at C (its cell is not readable at C or starts after C, or Q is itself the old path of a more recent retained move) **and** (ii) the cell of P is readable, by the permissions rule alone, in at least one permissions state prior to C (cuts and maskings are ignored here: it suffices that P was readable at some point). P is then hidden in all the commits prior to C. A move that is not retained is ignored: neither bound nor exclusion.
6. **Bounds**: the sorted set B1 < B2 < … < Bk of the distinct period starts and of the commits of retained moves, **in history order**, from the oldest to the most recent. For the commits prior to Bj (and later than or equal to Bj-1), are hidden: the cells whose start is ≥ Bj, and the old paths of the retained moves whose commit is ≥ Bj. Each period therefore accumulates all the restrictions in force during this period (permissions and moved paths). In a period, the exclusion of an old path P is only written if P is in what the identity reads during this period (a visible cell): otherwise it would change nothing. The "oldest bound" of the requirement on merges (`vue-filtree` capability) is B1.
7. **Form**: `:~(history="no-splice")[:rev(<B1:F0,<B2:F1,…,_:Fk)]`. Reads: "for the commits prior to B1, keep F0; prior to B2, keep F1; …; for the others (`_`), keep Fk"; the first rule that matches wins; `history="no-splice"` prevents josh from splicing back the earlier history. A single `:rev`, at the first level. The Bj are full commit identifiers (40 characters). F0 is `empty` if nothing is visible before B1. Without any bound: Fk alone. **The gateway MUST sort the bounds in history order**: reversed, they leak (scenario 21).
8. **Expression of a period** (forms of the table below): if the root cell is visible, `:exclude[…]` of the hidden subtrees and of the masked old paths; otherwise, composition `:[…]` of the visible subtrees, from which the masked old paths are excluded. A hidden subtree that contains a visible cell is written `:[::d]:exclude[::d/visible/]` (re-inclusion inside the exclusion), and so on going down. A hidden path, including the old path of a moved file, is written **without a trailing slash**, a visible path **with** one (D23). `.org/` is added for a human starting from the first valid state (it counts as a cell whose period start is this commit), excluded for an agent. The old paths are written one per file, from the output of the detection command, without per-folder compaction in the MVP: a file deleted from a folder before this folder is moved does not appear in this output and stays visible with its history (verified, scenario 21). Excluding the whole folder (`::dev/projet-x`) would also mask this file: it is not used.

Example, carole became HR director at commit G, everything else being visible since the first commit:
`:~(history="no-splice")[:rev(<G:exclude[::rh/direction],_:nop)]` (`nop`: filter that changes nothing).

Verified examples (scenario 21) for bob, who reads everything except `rh/direction/`, when `dev/secret.md` is moved to `rh/direction/` at commit C:
- move alone: `:~(history="no-splice")[:rev(<C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])]`;
- other right (`rh/private/`) granted at commit G **after** C: `:rev(<C:exclude[::rh/direction,::rh/private,::dev/secret.md],<G:exclude[::rh/direction,::rh/private],_:exclude[::rh/direction])`;
- G **before** C: `:rev(<G:exclude[::rh/direction,::rh/private,::dev/secret.md],<C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])`;
- two files moved at two commits Ca then Cb: `:rev(<Ca:exclude[::rh/direction,::dev/a.md,::dev/b.md],<Cb:exclude[::rh/direction,::dev/b.md],_:exclude[::rh/direction])`;
- folder `dev/projet-x/` moved at commit Cx, written file by file from the detection command: `<Cx:exclude[::rh/direction,::dev/projet-x/x1.md,::dev/projet-x/sous/x2.md]` in the chain, `dev/projet-x/ancien.md`, deleted before Cx, staying visible;
- view of an agent that reads `company-brain/` and `dev/`, when `dev/a.md` is moved to `rh/direction/` at commit C: `:rev(<C:[::company-brain/,::dev/]:exclude[::dev/a.md],_:[::company-brain/,::dev/])`;
- reorganization inside `rh/direction/` (`rh/direction/a.md` renamed within this same folder): not retained for bob; retaining it wrongly (one more bound, exclusion of `rh/direction/a.md`) gives the same head identifier.

(these forms are written, as always, inside `:~(history="no-splice")[…]`).

### Filter and address forms verified on josh-proxy `r26.08.28`

| Form | Use | Proof |
|---|---|---|
| `::d/` | one folder | 01 |
| `:[::a/,::b/]`, `::file`, `:exclude[…]` in a composition | several folders, one file, a subfolder removed | 02 |
| `:~(history="no-splice")[:rev(<G:F,_:F')]` | cut in time, fast-forward, push | 06, 07 |
| `:rev(<G:empty,_:F)` | period without access; only the last period written | 13 |
| `:exclude[::d]` alone, or with several paths | "everything except"; a new folder at the root appears without changing the filter; a neighbor with a close name (`d-publique/`) stays visible | 14, 17, 20 |
| `:rev(<G:exclude[::d],_:nop)` | "everything except" with a cut in time; fast-forward and push | 14, 20 |
| `:[::a/,::d/ouvert/]`, `:exclude[:[::d]:exclude[::d/ouvert/]]` | open folder inside a closed folder | 15, 20 |
| `:[::d/]:exclude[:[::d/s]:exclude[::d/s/t/]]` | exclusion then nested re-inclusion | 15, 20 |
| `:~(history="no-splice")[:rev(<C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])]` | file moved at commit C into a closed folder, for whoever reads everything except `rh/direction`: old versions and commits that only touched it masked, file recreated later at the same path visible, push accepted; combinations with another grant and several moves (section 7, "Algorithm"): bounds from the oldest to the most recent, each period accumulates its restrictions; moved folder written file by file | 21 |
| `:rev(<C:[::company-brain/,::dev/]:exclude[::dev/a.md],_:[::company-brain/,::dev/])` | view composed of several folders (agent) with an old path masked | 21 |
| `<repository>.git@refs/heads/main<filter>.git` | read limited to `HEAD` and `refs/heads/main` (an object of another branch is refused); **does not limit writing**: a push to another branch is accepted | 16 |
| `<repository>.git@<40-character upstream commit><filter>.git` | view of a specific upstream commit, even if `main` advanced, also with `:rev` (same identifiers as the unpinned view); advertises `HEAD` and `refs/heads/_<commit>`; a push to `refs/heads/main` through this address is accepted if `main` is still this commit, refused otherwise; a push to `refs/heads/_<commit>` is refused. Abbreviated identifier: HTTP 400; unknown: HTTP 500; does not combine with `@refs/heads/main` | 18, 20 |

**A hidden path is written without a trailing slash, a visible path with one** (`:exclude[::rh/direction]`, `:[::rh/]:exclude[::rh/direction]`, `:exclude[:[::rh]:exclude[::rh/public/]]`). With or without a trailing slash, the view and its commit identifiers are the same (scenario 20). But josh accepts a **file** pushed with the name of a folder and replaces with this file the whole folder in the upstream repository, hidden content included, in two cases: the folder is removed by an exclusion written with a trailing slash (`:exclude[::rh/direction/]`, scenario 17; `:exclude[:[::rh/]:exclude[::rh/public/]]`, form of scenario 15, scenario 20), or it is included without a trailing slash around an exclusion (`:[::rh]:exclude[::rh/direction]`, scenario 20). With the rule above, the same push has no effect on the hidden content (scenarios 17, 20). The gateway refuses such a file before josh anyway (`controle-push` capability, requirement "Paths close to a path of the repository refused").

**Address served by the gateway**: always the address pinned on the head H of the computation (D20), for reading as for writing. It only advertises one reference, which already limits reading to one commit of `main`; the form `@refs/heads/main` is therefore not used (the two do not combine: `@<commit>@refs/heads/main` and `@refs/heads/main@<commit>` are refused, scenario 20). With a filter cut in time (`:rev`), it gives the same identifiers as the unpinned view, an existing clone fast-forwards to a more recent pinned view, and the guard at push holds (scenario 20). The advertised name `refs/heads/_<H>` accepts no push: the write targets `refs/heads/main`.

**Forbidden forms**: `:pin`; `:rev` placed in a composition (refused by josh, scenario 06); `:rev` without `history="no-splice"` (the earlier history leaks, scenario 13); `<=G` (refused by josh); doubled colons in front of a composition, `::[]` (refused, scenario 13; `empty`, `:empty`, `[]` and `exclude[:/]` are equivalent, the retained form is `empty`); an exclusion followed by an inclusion in a chain, which reopens nothing (scenario 15); writing all the access periods in `:rev` (the old ones stay visible, scenario 13); a hidden path written with a trailing slash, or an inclusion without a trailing slash around an exclusion (scenarios 17, 20); the address without pinning, which serves all the branches (scenario 16); **`:rev` bounds that are not in history order** (from the oldest to the most recent): reversed, the masking of a moved file no longer applies, or a folder prior to its grant becomes visible again (scenario 21).

**To be proven**: re-inclusion on more than two levels; maximum filter length accepted by josh-proxy, which grows with the number of files moved out of a folder the identity reads to a path it does not read (task 6.8); and the complete algorithm on the cases of the following table (tasks 2.5 and 2.10).

### Cases of the visibility rule

| Case | Effect for claire (reads `rh/`, never `rh/direction/`) |
|---|---|
| `rh/direction/` deleted at commit S | nothing of `rh/direction/`, in any commit |
| `rh/direction/.permissions` deleted at commit S | `rh/direction/` visible starting from S, state at S |
| `rh/direction/` renamed `rh/comite/` with its `.permissions` | neither one nor the other, in any commit |
| `inherit: false` → `true` at commit O | `rh/direction/` visible starting from O, state at O |
| carole: grant G1, removal R, grant G2 | for carole: visible starting from G2 only; a clone made between G1 and R can no longer fast-forward |
| `rh/notes.md` moved by `git mv` to `rh/direction/notes.md` at commit C | no version of `rh/notes.md` prior to C; neither C nor the commits that only touched this file |
| same move, with modification in the same commit | refused at push (D11; the D29 exception only applies to a rename alone); if it were made outside the gateway: not detected, earlier versions of `rh/notes.md` visible |
| `rh/notes.md` deleted at commit M, same content added under `rh/direction/` afterwards | not detected: versions prior to M visible |
| `rh/notes.md` moved to `rh/comite/notes.md` (read by claire) at commit C, then `rh/comite/` closed at commit F | neither `rh/comite/notes.md` nor `rh/notes.md`, in any commit |
| `rh/direction/a.md` renamed `rh/direction/archives/a.md` | nothing changes: move not retained for claire, filter and view unchanged |
| already used repository: rename then merge before the migration commit M | move not retained (no right before M); view served, which starts at M |

### Known limits

- **Message of a commit that became mixed — to be confirmed by Antoine** (limit 1 of `proposal.md`). A commit accepted normally, because its paths then had the same readers, becomes mixed after a later restriction or move: it stays visible, reduced to its visible changes, with its original message, for those who still read one of its paths (observed in scenario 21: the commit "secret v3 et autre" stays visible with its message for bob after the move of `dev/secret.md`). The case therefore exists in normal operation, for any commit prior to a change of readers. The push check (D11) only applies to the readers at the time of the push. Antoine had only refused the form "mixed commit made directly on GitHub", which the branch rule (D30) reserves to a voluntary lifting by a repository administrator (scenario 03).
- **Commits made directly on GitHub — residual case**: they escape all the push checks, but are only possible if a repository administrator voluntarily lifts the branch rule (emergency procedure, section 10). Such a lifting is observable afterwards in GitHub, not preventable.
- **Undetected move — to be confirmed by Antoine**: only an exact rename masks the old versions (D28). A rename with modification in the same commit (refused at push across a readers boundary), a deletion then an addition in two commits, or a copy then the deletion of the original are a deletion and a creation: the old path keeps its history visible. Documented gesture: `git mv` alone, then modification in a following commit. Placing confidential content in a closed folder from its creation stays the safest.
- **The disappearance of a moved file reveals that it still exists — to be confirmed by Antoine** (limit 8 of `proposal.md`). After a move into a closed folder, the person who read the file sees their history rewritten and the file disappear from its whole past, whereas a simple deletion would leave a deletion commit visible. They can deduce from it that the file still exists, at a place they do not read; they learn neither its current content nor where it is. It is the direct consequence of the requested masking (D28).
- **Length of the filter with moved files**: each file moved out of a folder that an identity reads, to a path it does not read, adds its old path to its filter, for the whole history (a folder of a thousand files it read adds a thousand paths). A reorganization inside a closed folder, or a move of a path it never read, adds nothing (move not retained). The maximum address length accepted by josh-proxy is not measured (task 6.8); beyond it, view unavailable (HTTP 503) for the concerned identity. No per-folder compaction in the MVP.
- **Hidden name guessable by whoever writes in the folder**: claire, `write` on `rh/`, sees her push of `rh/direction/x.md` refused and that of `rh/zzz/x.md` accepted; she therefore knows that `rh/direction` exists. She can even test without writing anything, by adding to the push a path that is certain to be refused. It is inherent to the check of writes; the message, for its part, says neither the role nor whether the path exists.
- **Clone that fails on a very active repository**: if `main` changes between two requests of the same clone, the clone is refused and must be run again (section 3).
- **Size of the filter**: no fixed cap on folders with their own permissions nor on periods (D26). The technical cap of josh-proxy remains to be measured (task 6.7) and will be recorded here; beyond it, the view of the concerned identity is unavailable (HTTP 503), never widened.
- **File of more than 100 MiB**: impossible to store, as on GitHub without Git LFS (D26).
- **Number of agents**: the agents table fits in a single file of 64 KiB at most (D27), hence on the order of 800 to 1,000 agents at most; beyond that, an evolution of the format will be needed (outside the MVP).
- **Restricting an open folder rewrites the history for its former readers — acceptance expected from Antoine** (limit 3 of `proposal.md`). Each existing copy receives a forced update. The real cost is the **volume**: each copy downloads its new view again almost entirely, as much as a fresh clone, because the rewritten commits no longer have a common ancestor with the old copy. Scenario 08 (356 bytes) was about a tiny repository and a recent access period; it does not apply to a folder present since the beginning. Measurements of scenario 22 (repository of 47 MiB, i.e. about 50 MB, and 250 commits; existing copy of the full view; 1 MiB = 1,048,576 bytes, 1 MB = 1,000,000 bytes). The times are only an order of magnitude, not reproducible values: less than one second locally for each fetch and each clone, network not included.

  | Hidden folder | Received by the copy | Fresh clone of the new view | Commit identifiers changed | Disk of the copy (before, after cleanup) |
  |---|---|---|---|---|
  | ≈ 10% of the content | 450 objects, 43 MiB (about 45 MB) | 43 MiB (about 45 MB) | 225 out of 225 | 91 MiB (about 95 MB), then 43 MiB |
  | ≈ 90% of the content | 98 objects, 4.6 MiB (about 4.8 MB) | 4.8 MiB (about 5 MB) | 49 out of 50 | 52 MiB (about 55 MB), then 4.8 MiB |

  Realignment of a copy (`vue-filtree` capability, requirement "Realignment of a copy after a rewrite"): without a local commit, `git fetch` then `git reset --hard origin/main`; with a local commit on a file that stayed visible, `git pull --rebase` works, as does `git pull` without an option when the setting `pull.rebase true` is set (recommended by `docs/protocol.md`); without this setting, `git pull` without an option is refused, and `git pull --no-rebase` always is; with a local commit that touches the now hidden folder, `git pull --rebase` stops on a conflict, and the sequence that works is `git rebase --abort`, `git format-patch --binary -1 -o <folder>`, `git reset --hard origin/main`, `git apply --index --exclude='<hidden folder>/*' <file>`, commit, push. Disk cleanup: `git reflog expire --expire=now --all && git gc --prune=now`. A file moved into a closed folder (D28) has the same price.
- **Unknown group, and membership of a group**: the refusal `groupe inconnu « x »` ("unknown group 'x'") lets a folder admin test the existence of a group. Likewise, the acceptance or refusal of a commit made only of moves (D29) depends on the members of the groups cited in the permissions of the two paths: by trying moves, someone who administers a folder can test whether a person belongs to a group they cannot read in `.org/` (section 8). Without effect for a human, who reads `.org/`; an agent that is admin of a folder could use it. The rule does not change.
- **Partial clone and shallow clone** (scenario 12): `git clone --filter=blob:none` (download the contents only on demand) is not supported, the server ignores it and makes a full clone of the view; `git clone --depth=1` (only the last commit) works.

## 8. Set of readers (check of mixed commits)

Normative definition: `resolution-droits` capability, requirement "Set of readers of a path". For a path P, it is the pair (A, S): A is true if `@all` gives at least `read` on P through the effective inheritance chain; S is the set of identifiers that have at least `read` on P (members of the groups, cited identifiers, super-admins), reduced to the agents only when A is true. Two paths have the same readers if their pairs are equal. For `.org/`, A is true and S is empty.

**Inclusion** (for D29, `resolution-droits` capability, requirement "Readers included in those of another path"): the readers of Q are included in those of P if A_Q true implies A_P true, and if each identifier of S_Q is in S_P or, when A_P is true, is a human person. In other words, whoever reads Q reads P. In migrated `brain/`, the readers of `rh/direction/` are included in those of `rh/`: a commit that only does `git mv rh/x.md rh/direction/x.md` passes. Confidentiality: this check only takes place if the person can write, hence read, all the paths of the push (D17); it reveals no hidden name. It does reveal, on the other hand, in addition to "same readers or not", the direction of the inclusion between the readers of paths they read, and thus, by trial, part of the composition of these readers: someone who administers a folder can write permissions that cite a person and a group, then test a move to know whether this person belongs to a group they cannot read in `.org/`. It is only a gap for an agent, which does not read `.org/`; same family as the "Unknown group" limit (section 7), rule unchanged.

The push check computes it in the permissions state produced by the checked commit, since it is this state that decides, with the following ones, who sees the commit (section 7). In migrated `brain/`: `dev/`, `rh/` and `.org/` have (true, {}); `company-brain/` has (true, {agent-brain}); `rh/direction/` has (false, {antoine, carole, etienne}).

## 9. The 7 checks of `docs/permissions-spec.md`

| No. | Existing check | In the MVP | Detail |
|---|---|---|---|
| 1 | Role per path (with semantic diff of `.permissions`, `.org/` rules) | **modified** | without `files:`, no more semantic diff: any change of `D/.permissions` requires `admin` on D; `.org/` modifiable by the super-admins only |
| 2 | Anti-erasure of hidden content (403 refusal) | **replaced** | josh-proxy preserves the hidden content when a visible folder is deleted (scenario 05); writing outside the view is refused explicitly (`non-autorise`) |
| 3 | Refusal of direct push if `push_mode: pr` | **postponed** (phase 2) | the `push_mode` key is refused from validation |
| 4 | Syntactic and semantic validation, self-exclusion | **in the MVP, modified** | stricter format; only the self-exclusion of `.org/admins.yaml` remains (decision no. 4) |
| 5 | Confidentiality boundary of the messages (mixed commits) | **in the MVP, modified** | by set of readers (section 8), without a bypass "flag", which was never defined; only exception, a commit made only of exact renames towards included readers (D29) |
| 6 | Filter imposed by the server | **in the MVP** | single address, 404 for any filter syntax; josh-proxy never exposed |
| 7 | No orphan `files:` entry | **not applicable** | `files:` refused |

Added checks: `main` branch only, fast-forward, linear history, write on the checked head (pinned address), push options refused, single `non-autorise` refusal and a single reason per path, trapped paths (name of a hidden path, case, Unicode form, symbolic links, submodules), size of a file and of a push at GitHub's thresholds (D26), size of a permission file limited to 64 KiB (D27), all or nothing, explicit refusal of the upstream repository, result read back in the upstream repository.

## 10. Deployment prerequisites

These points do not depend on the product; without them, its guarantees do not hold.

1. **Only the gateway updates `main` — mandatory, settled by Antoine on 12/9/2026 (D30)**. On the upstream repository, a branch rule ("ruleset" at GitHub) reserves the update of `main` to the single identity with which the gateway writes in the upstream (`image-deployable` capability, requirement "Write on main reserved to the gateway"). On GitHub.com: *Settings → Rules → Rulesets → New branch ruleset*, state *Active*, target `main`, rules "Restrict updates" (block updates), "Restrict deletions" (block deletion), "Block force pushes" (block forced writes) and "Require linear history" (linear history), and an exemption list ("Bypass list") reduced to the gateway's identity alone. No third-party application (GitHub integration, bot, continuous integration) writes directly.
2. **Reading of the GitHub repository reserved** to the super-admins and to the gateway's identity: the rule of point 1 only limits writing, not reading. Whoever reads the GitHub repository reads everything, hidden content included.
3. **Gateway identity at GitHub** limited to the single upstream repository, for reading and writing. In the MVP, it is the token of the `UPSTREAM_TOKEN` variable; the form of this identity is question T8 (section 12).
4. **Google web OAuth client** (application declared at Google for sign-in) with the return address `PUBLIC_URL/auth/callback`, for the `oidc` provider. An instance deployed for real users uses `oidc`: the `dev` provider is reserved to local development (D32).
5. **Service accounts of the agents**: in a Google Cloud project of the company, without an exported key, with a named list of the people and services allowed to use them (whoever can obtain a token for the account becomes the agent, D7); token requested with the email included (`identite` capability).
6. **No shared cache** (corporate proxy, content delivery network) between the clients and the gateway that would ignore `Cache-Control: no-store, private`.
7. **Memory and temporary folder of the instance** sized to receive a push of 2 GiB, GitHub's limit (D26): the gateway receives every push in a temporary repository before checking it, and on Cloud Run this folder consumes the instance's memory. Value to be set after measurement (task 7.7).

### Order of putting into service

1. **Migration commit** that adds `.org/` and the `.permissions`, made directly on GitHub by a super-admin (for `brain/`: task 10.1).
2. **Enabling the branch rule** of `main` (prerequisite no. 1).
3. **Startup of the gateway**.

After step 2, every write goes through the gateway: no more pull request merged on GitHub, no more bot or continuous integration that writes directly (a bot that must write becomes an agent declared in `.org/agents.yaml` and pushes through the gateway).

**Already used repository** (answer to Antoine's question of 12/9/2026 on T6: "is it enough to add the permissions?"). Yes: an existing repository is put into service by the single migration commit that adds the permission files, then steps 2 and 3. Consequences: all writes then go through the gateway; a single branch, `main`, with linear history (the other branches are neither served nor modifiable, D10); the history prior to the migration commit is invisible through the gateway, for everyone, `.org/` included (current rule, D12); its renames and its merges are no obstacle: no move prior to the migration commit is retained (section 7), the oldest bound is therefore at the earliest this commit, and an earlier merge does not trigger the 503 refusal of the requirement on merges (`vue-filtree` capability). The alternative that would keep this history is question T9 (section 12), not settled; the choice of the real repository remains question T6.

### Emergency procedure

After putting into service, a direct write on GitHub is **exceptional**: an administrator of the GitHub repository voluntarily disables the branch rule, makes the fix directly on GitHub, then re-enables the rule (`image-deployable` capability, requirement "Emergency procedure on the upstream repository"). Cases planned by the specification: no real super-admin left after a typo in `.org/admins.yaml` (`format-permissions` capability); permission file invalid at the head, which makes the gateway unavailable for everyone, push included. During the lifting, everything that is written escapes the push checks; the rules D12 (transparent invalid state), "Invalid permission files at the head of main" (HTTP 503) and "Linear history required for the cut" (HTTP 503) are the second-line defense.

### What the branch rule guarantees (GitHub documentation, survey of 12/9/2026)

- **No custom check on the GitHub.com side**: GitHub.com does not run a script provided by the customer at the reception of a push ("pre-receive hook"); it is reserved to GitHub Enterprise Server, the version one installs on one's own premises. A check on the person's workstation (local "hook") can be disabled: it guarantees nothing. It is the gateway that plays this role for everything that goes through it; the branch rule closes the rest. (GitHub page "About pre-receive hooks")
- **Required plan**: for a private repository, branch rules require the Pro plan (repository of a personal account) or Team / Enterprise Cloud (repository of an organization); they are not available in the free plan. This sentence comes from the source file of the documentation, not from the published page: **to be confirmed by a real test** (task 10.7). (GitHub page "About rulesets")
- **Administrators**: any repository administrator or organization owner can disable or modify the rule. The guarantee is therefore "except voluntary action of an administrator", **observable afterwards** ("Rule Insights" tab, version history of the rule, audit log of the organization) but **not preventable**. (GitHub page "Managing rulesets for a repository")
- **Not settled by the documentation, to be verified by a real test** (task 10.7): that "Restrict updates" also blocks the modification of a file in the web interface and through the API, and the merge of a pull request; that an exempted actor also escapes the push rules per path. (GitHub page "Available rules for rulesets")
- **Gateway identity, three options** (question T8):
  - (a) **fine-grained token of a technical account**, exempted through a team reduced to this single account; an exemption "by a role" would exempt all the holders of this role, not only the gateway: option (a) therefore only holds through a team reduced to the single technical account; token lifetime from 1 to 366 days;
  - (b) **GitHub application** ("GitHub App") exempted by name, permission "Contents: Read and write", installed on this single repository: it is the option that exempts the fewest people; its token expires after one hour and is regenerated with the application's private key;
  - (c) **deploy key**: SSH only, incompatible with the HTTPS through which the gateway talks to josh and to GitHub.

## 11. Gaps with the existing documents

- **`docs/permissions-spec.md`**: `files:`, `push_mode` and `history_on_grant` refused whatever their value; `.permissions` in `version: 2` only; principals in lower case; built-in `@all` and `all.yaml` refused; new `.org/agents.yaml`; `.org/` modifiable by the super-admins only and `owners` key of the groups refused (against §2, which gives the owners the management of their members); an agent is a member of no group; visibility of `.org/` fixed; visibility defined commit by commit; checks revised (section 9); push refusals returned in the Git protocol (`remote: git-acl: refusé : …`) and not as HTTP 403, with a single code for any unauthorized write; safeguard no. 4 relaxed (decision no. 4).
- **`docs/permissions.schema.json`**: accepts upper case, `version: 1`, `files`, `push_mode`, `history_on_grant`, `owners`; the MVP is a strict subset of it. Checking migrated `brain/` against it is a task (10.2), not a requirement.
- **`docs/architecture.md`**: josh-proxy as a local process instead of embedded `josh-core`; the syntax `:rev(<=M2:empty)[::bob.md]` is refused by josh, the retained form is the one of section 7; `:rev` cannot be in a composition; no more embedded web front end in the MVP; the gateway filters the list of references itself.
- **`docs/protocol.md`**: `--filter=blob:none` is not supported (the server ignores it); no automatic retry of the push; no remote branches `feat/bob` nor projection of branches; the purge "triggered on a server signal" is impossible, only the documentation of the purge command is delivered; the volume of a fetch after revocation (4 objects, 356 bytes) only applies to a small repository and a recent access period: when the removed folder was readable since the beginning, the copy downloads again almost its whole view (scenario 22, section 7); after a new grant, a clone of an earlier period must be redone.
- **Quantified limits**: the thresholds of `docs/roadmap.md`, `docs/architecture.md` and `README.md` (target repository < 200 MB, persistent cache beyond about 1 GB or 20,000 commits, startup delays) are performance hypotheses to be measured, not imposed limits; the only limits imposed on users are GitHub's (D26), plus 64 KiB per permission file (D27).
- **`docs/roadmap.md`**: `explain`, admin screen and `files:` leave phase 1; with the `oidc` provider, 6 mandatory variables and 3 optional ones (`PORT`, `IDENTITY_PROVIDER`, `OIDC_ISSUER`) instead of 5, and only 2 mandatory ones with `dev`; renaming of the variables (`GITHUB_REPO` → `UPSTREAM_REPO_URL`, `GITHUB_TOKEN` → `UPSTREAM_TOKEN`, `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` → `OIDC_CLIENT_ID` / `OIDC_CLIENT_SECRET`); **Go / No-Go criterion relaxed**: tests 2 (cold start on Cloud Run) and 3 (concurrency) no longer block the MVP, the condition becomes task 1.
- **`README.md`**: same points (variables, `josh-core`, `--filter=blob:none`, web interface).
- **`brain/company-brain/SKILL.md`**: cites `rh/grille-salaires.md` and `push_mode: pr`; updated with the migration of `brain/`.
- **`tests/idp/`**: the suite configures the audiences through `OIDC_AUDIENCES` (with a "command-line" client `gitacl-cli`), the agents through `OIDC_SERVICE_ACCOUNTS`, and the clock tolerance through a variable; the MVP sets the audiences to `OIDC_CLIENT_ID` + `PUBLIC_URL`, reads the agents in `.org/agents.yaml` and fixes the durations. The suite will have to follow (task 5.6). It remains the suite of the `oidc` provider only; its sentence "no test mode" applies to this provider, the product rule being amended by D32.
- **Identity in `README.md`, `docs/architecture.md`, `docs/protocol.md`**: OIDC sign-in with Google Workspace is the only identity there; in the MVP, it is the `oidc` provider of an interchangeable building block, next to the `dev` provider (D31, D32). A cross-reference note is added there.

### Gaps observed between `server/` and this specification as of 12/9/2026

Source: the twelve gaps recorded by the `tests/e2e/` suite (`ecart` function of each scenario, summary in `tests/e2e/README.md`), which runs the gateway of `server/` as is. The suite writes its data set in the format that `server/` actually reads, the one of `docs/permissions-spec.md` v2 (`@all` is the file `.org/groups/all.yaml`). This table **does not arbitrate**: the last column only says what nature each gap is. Three natures: **reproduced security defect** (the suite shows content served to someone who should not read it); **not yet built** (the function of the specification does not exist yet in `server/`); **format choice to be settled** (`server/` follows another format or another permissions rule than this specification; to be settled between Antoine and Étienne).

| Point | Specification | Observed in `server/` | e2e scenario | Nature |
|---|---|---|---|---|
| Reading of the permissions and of the view at the same commit (section 3, D20, D35) | the content of a commit is never served with permissions prior to this commit | rules kept 5 s, read by a separate fetch; josh view not pinned, at the head of the moment: a commit that adds a file and restricts its folder is served with the old rules during this delay | 08 | reproduced security defect |
| Permission file invalid at the head (`format-permissions`) | HTTP 503 for everyone, nothing served | last valid rules kept; a restriction made in the same commit is not applied; 503 only if no valid rule was ever loaded | 03 | reproduced security defect |
| Hardened josh-proxy (D3, `image-deployable`) | hidden object refused when requested by its identifier | `server/README.md` launches josh-proxy without the three `uploadpack.*` settings: hidden blob and commit served by their identifier (refused when josh is hardened, scenario 01) | 09 | reproduced security defect |
| `main` branch only (section 3, D20) | only `HEAD` and `refs/heads/main` advertised | all branches and tags advertised and served, filtered (nothing of the hidden folder in the branch) | 05 | not yet built |
| Cut in time (`vue-filtree`, "Visibility rule"; section 7) | nothing prior to the grant | permissions of the head applied to the whole history: after a grant, the earlier versions of the folder are visible ("full history" behavior acknowledged by `docs/plan-passerelle-fetch.md` §4) | 04 | not yet built |
| Hidden path without a trailing slash (D23) | `:exclude[::rh/direction]` | `:exclude[::rh/direction/]` | 01 | not yet built (rule that only matters at push, refused as a whole by `server/`) |
| Identifier presented by `git` (`identite`, "dev provider") | the token, sent as the password, is the identifier | the identifier is the user name, the password is not read (user `x`, password `alice` → identity `x`) | 02 | format choice to be settled |
| Built-in `@all` (D6) | any recognized person reads what `@all` reads | `@all` is the group `.org/groups/all.yaml`; a person absent from the file does not read the root (403) | 02 | format choice to be settled |
| Reading of `.org/` (`resolution-droits`, "Permissions on .org") | `.org/` visible to any human person | `.org/` follows the permissions of the root: a person outside `@all` does not see it | 01 | format choice to be settled |
| Agents (D7, `.org/agents.yaml`) | an agent is never a reader of `.org/` nor a member of `@all` | no notion of agent: `agent-brain` is a name like any other | 01 | format choice to be settled |
| Undeclared agent (`identite`) | HTTP 401 | no notion of agent: `agent-inconnu` is a name without rights (403) | 02 | format choice to be settled |
| Upper case in an identifier (`format-permissions`) | refused | `Alice` accepted, name distinct from `alice`, without rights | 02 | format choice to be settled |

Apart from these twelve gaps, the suite records two behaviors that also touch security: the password is not verified, anyone obtains the view of the super-admin by presenting themselves under their name (e2e scenario 02, observation; `server/` announces it at startup and in its instructions, and the plan says it is temporary); and a copy made during a grant keeps on disk the content removed afterwards (e2e scenario 04, observation; limit 4 already accepted).

## 12. Questions for the meeting

What is a measurement or a proof to be made is not a question: it is in `tasks.md` (push assembly: task 1; cost of a push and cold start: 1.6 and 8.7; filter size accepted by josh: 6.7 and 6.8; memory of a push of 2 GiB: 7.7; simultaneous pushes: 7.5; clones that fail on a very active repository: 6.6; signed commits: 2.8; josh upgrade: 2.9; real test of the GitHub branch rule: 10.7).

### To be settled

| # | Question | Option A | Option B | Recommendation |
|---|---|---|---|---|
| T1 | Cut in time at the grant | keep it: a new reader sees nothing prior to their right. Consequence: about half of the complexity of the MVP (periods, imposed linear history, invalid states, history rewritten for the readers when restricting, masked moves) | "granting a right shows the whole history" of the folder. Consequence: MVP clearly simpler, but everything written before the grant becomes readable | **A**: it is the central promise, and it is proven feasible (scenarios 06, 07, 13, 14, 20, 21). B remains the first lever if the MVP must shrink |
| T2 | Language of the gateway (Rust mentioned in the discussion of 12/9/2026, to be confirmed) | Rust. Consequence: single binary, path open towards `josh-core` (josh's library), already written in `brain/dev/choix-tech.md` | Go or Node. Consequence: faster to write (Node served for the identity suite), but `josh-core` would later require a rewrite | **A**, Rust |
| T6 | Real upstream repository of the first deployment | migrate an existing repository by the single migration commit (section 10, "Already used repository"). Consequence: its history prior to the migration is invisible for everyone (D12), `.org/` included, unless T9 decides otherwise | start from a new repository at launch. Consequence: nothing invisible nor misleading; the old repository stays archived separately | **designate the repository**; B if the old history brings nothing, since it would be invisible anyway. `brain/` is only an example data set stored in this repository |
| T7 | `web/` (Next.js application published on Vercel), `site/` and `examples/` | delete `web/` and remove or protect its public deployment, delete `examples/company-repo/`, update `site/` or delete it (decisions no. 6 and 7, option A) | keep `web/` as a second service. Consequence: two deployments, and an interface that describes a format different from the MVP | **A**. **To be settled by Étienne, later** (instruction from Antoine of 12/9/2026); the fate of the Vercel deployment is part of it |
| T8 | Gateway identity on the GitHub side, the only one exempted from the branch rule (D30, section 10) | (b) GitHub application exempted by name, installed on this single repository, permission "Contents: Read and write". Consequence: the `UPSTREAM_TOKEN` variable would be replaced by the application identifier, the identifier of its installation and its private key, and the gateway would renew the one-hour token in memory | (a) fine-grained token of a technical account, exempted through a team reduced to this single account (an exemption by a role would exempt all the holders of this role). Consequence: current configuration unchanged, but one more account to manage and a token of 1 to 366 days to renew by hand. (c) deploy key: rejected, SSH only | **(b)**: it is the option that exempts the fewest people. As long as T8 is not settled, the specified configuration stays `UPSTREAM_TOKEN` |
| T9 | History prior to the migration of an already used repository (question asked to Antoine on 12/9/2026) | keep it invisible through the gateway (current rule, D12). Consequence: nothing of the old history can leak; it stays readable on GitHub by the super-admins only | apply the first valid permissions to the whole earlier history. Consequence: the history is kept, but sensitive content deleted before the migration becomes readable again by all those who read its folder, and an old history with merges comes into play (cut in time not safe, 503 refusal possible) | **A**, current rule, as long as Antoine does not choose B; changes nothing in the specification |
| T10 | Technical form of the identity building block ("plugin"); the participants in the discussion of 12/9/2026 did not yet know what form to give it. Three options: (1) **providers built into the image**, behind an internal interface of the code, chosen by configuration; adding one = contributing code to the project; (2) **"external call" provider**: the gateway sends the token to an HTTPS address configured by whoever deploys, which answers the identity; everyone writes the verification in the language of their choice without touching the proxy; (3) **dynamically loaded code** (library or module loaded at startup) | (1). Consequence: no network hop nor additional point of failure; but each new provider goes through the project | (2). Costs: latency on each Git request; the gateway depends on the availability of this service (its outage gives the "unavailable" answer, HTTP 503, D34); a cache of the answers is needed, hence a validity period during which a removed identity stays accepted; the channel must be secured (https, authentication of the gateway to the service, answer never taken from a third party). (3): heavier to secure (third-party code in the process that holds the upstream token) and to distribute (one version per platform) | **(1) for the MVP** (`oidc` and `dev` built in); **(2) as the next step**: the interface of the `identite` capability is written to allow it without other changes (input: the token alone; output: typed identity, refusal or "unavailable", D34; no access to the repository, D33). Without the "unavailable" answer, an outage of this service would have given 401s and made valid tokens be erased: the claim "without change" was only true with it. (3) not recommended |
| T11 | Additional safeguard of the `dev` provider (proposal, not a requirement) | with `dev`, refuse any request arrived through a relay, recognized by the presence of a forwarding header (`X-Forwarded-For` or `Forwarded`, which load balancers and reverse proxies add). Consequence: a hosted deployment behind a load balancer (Cloud Run, Fly) is blocked in fact; does not protect from a direct exposure without a relay | stick to the required safeguards (never by default, explicit value, warning, documentation) | **A**, to be validated: inexpensive, and it closes the most likely case of exposure by mistake, a deployment on a hosting platform |
| T12 | Scope of the CLI with `oidc` (principle of the CLI agreed on 12/9/2026) | the CLI opens the gateway's sign-in page and the person pastes the token into the CLI. Consequence: no identity change on the gateway side; manual sign-in again every hour | the CLI itself drives the browser sign-in (OAuth client "desktop application", like `gitacl-cli` of the suite) and renews the token. Consequence: a second audience accepted by check 7, a renewal to be specified | **A in the MVP**, B to be studied afterwards; also to be settled: storage of the token (protected file or system keychain, also with `dev`), `whoami` without a call to the gateway, how the CLI knows that a gateway is in `dev`, `http` address accepted or not for a local `dev` instance; names of the commands (`cli` capability, proposed) |

T10, T11 and T12 come from the architecture discussion of 12/9/2026. Question T5 (quantified limits) is settled: limits modeled on GitHub's, decision D26; the numbers are kept so as not to break cross-references.

### Settled on 12/9/2026 (Antoine)

- **T3** (invalid permissions state in the middle of the history): removed from the questions. The case can no longer arise through the gateway (the push check refuses any invalid permission file) nor, with the branch rule (D30), directly on GitHub. The recommended option A ("transparent", D12) stays the specified behavior, as a second-line defense if an administrator lifts the rule.
- **T4** (`@all` group): option A validated (D6).
- **Limit 1, form "mixed commit made directly on GitHub"**: refused ("that's not possible"); with D30, this form is now only a residual case. The limit comes back in another form, to be confirmed ("Pending" below).
- **Limit 6** (direct commits on GitHub outside any check): accepted; with D30 it now only applies to the residual case of a voluntary lifting of the rule by an administrator (section 7).
- **Limit 2** (file moved into a closed folder): refused; old versions masked (D28, D29).
- **Limits 4 and 5** (content already cloned, hidden name guessable by whoever writes): accepted.
- **Pending**: limit 3 (restricting a folder rewrites the history for its former readers; this point was until now among the choices "to be recorded without debate"): figures of scenario 22 written (section 7), Antoine's acceptance expected. New residual limit "undetected move" (section 7): to be confirmed by Antoine. Limit 1 in its normal operation form, "message of a commit that became mixed" after a restriction or a move (section 7): to be confirmed by Antoine. New limit 8, "the disappearance of a moved file reveals that it still exists" (section 7): to be confirmed by Antoine. Orchestrator's choice to be reported: stop of the startup in `dev` if an `OIDC_*` variable is present; documentation of `dev` that targets repositories containing real or sensitive data rather than any real GitHub repository. Choice of the review of 12/9/2026 to be reported: typed answer and "unavailable" answer of the identity building block (D34); `cli` capability proposed, with five requirements.

### To be recorded without debate

- **Group owners removed**: only the super-admins modify `.org/` (D8); to be reintroduced in phase 2 if they become a bottleneck.
- **Agents**: prefix `agent-`, never in `@all` nor in a group, rights given by their identifier (D7).
- **Author of a commit** not compared to the person who pushes: the log is authoritative.
- **Signed commits**: nothing is guaranteed in the MVP (task 2.8).
- **Email reassigned after a departure**: remove the person from `.org/` at their departure; afterwards, table identifier ↔ permanent Google identifier.
- **External identities or second domain**: postponed to a `version: 3` format.
- **No automatic retry** of a push refused because of concurrency (D13).
- **Upgrade of josh-proxy** only after a green run of the strict suite (task 2.9); **upgrade of git** in the image tested the same way (task 2.11).
- **Go MVP under the condition of task 1** (decision no. 8).

## 13. Traceability

"To be written": no existing test covers the requirement. `p0-NN` refers to `tests/phase0/scenarios/NN-…` (22 scenarios); `e2e-NN` to `tests/e2e/scenarios/NN-…` (10 scenarios, gateway of `server/` in front of hardened josh); `idp n` to the cases of `tests/idp/cases.mjs`. **josh**: what the scenario proves on josh-proxy alone, without a gateway (it is either the means the gateway will use, or the flaw it must close). **gateway**: what remains to be built and tested in the gateway; as long as this test does not exist, the requirement is not proven.

| Capability | Requirement | Existing test |
|---|---|---|
| format-permissions | Recognized permission files; Common YAML rules; Limited size of a permission file; Strict types; Fields of a .permissions file; Keys not supported in the MVP; Principals and roles; Built-in @all group; .org/admins.yaml file; Group files; .org/agents.yaml file | to be written (unit tests of the validator) |
| format-permissions | Invalid permission files at the head of main | e2e-03 (gap: `server/` keeps the last valid rules; 503 only without any valid rule) |
| resolution-droits | Resolution algorithm; Order of the roles and strongest role; No access by default; Inheritance cut; Group membership; Super-admins; Permissions on the .permissions files; Permissions on .org; Folder without a local admin; Set of readers of a path; Readers included in those of another path | to be written (unit tests on migrated `brain/`) |
| resolution-droits | A single reference state per request; Permissions cache indexed by the head | to be written (end to end; frequency of failures: task 6.6) |
| identite | Identity building block interface (including "unavailable" → 503); Shape of the returned identity (including the type); Agents recognized by the core (including the email that imitates an agent identifier); Token invisible to the rest of the product | to be written (interface conformance tests, task E.5); agents: idp 15, 20, 27 with the table read from a variable |
| identite | Choice of the identity provider; dev provider, the token is the identifier; dev provider never implicit; dev provider flagged; dev provider documented as dangerous | to be written (tests of the `dev` provider, tasks E.3, E.4, E.7) |
| identite | Only accepted proof of identity (oidc provider) | to be written (access token) |
| identite | Check of the issuer (oidc provider) | idp 24, 25; unreachable issuer: to be written |
| identite | Public keys of the provider (oidc provider) | idp 16, 21, 22; keys address unreachable during a rotation (503): to be written (task 5.5) |
| identite | Algorithm and signature (oidc provider) | idp 17, 18, 19, 23 |
| identite | Issuer and audience of the token (oidc provider) | idp 11, 12, 13 |
| identite | Dates of the token (oidc provider) | idp 8, 9, 10, 28 |
| identite | Nonce of the browser sign-in (oidc provider) | idp 14 |
| identite | Email present and verified (oidc provider) | idp 5, 6; email in upper case lowered: to be written (task 5.6) |
| identite | Recognition of an agent (oidc provider) | idp 4, 15, 20, 27 (table read from a variable, to be adapted to `.org/agents.yaml`); declared personal account: to be written |
| identite | Token of an agent (oidc provider) | to be written (fake provider only) |
| identite | Recognition of a person (oidc provider) | idp 1, 3, 7; idp 2 to be adapted (it goes through the second client `gitacl-cli`, which the MVP no longer accepts, task 5.6); prefix `agent-`: to be written |
| identite | Token presented by git | idp 27 to 29; idp 26 to be adapted (client `gitacl-cli`, task 5.6) |
| identite | Sign-in page (oidc provider) | idp 1 (flow on the provider side); page: to be written |
| identite | Sign-in cookie (oidc provider) | to be written |
| identite | Non-revocable token and manual renewal (oidc provider) | to be written |
| cli | Sign-in to a gateway; Sign-in in dev mode; Token provided to git for the single recorded gateway; Sign-out and erasure of the token; Who am I | to be written (task E.9) |
| vue-filtree | Single address of the repository | p0-10 (filter in the address refused by the demonstration gateway); e2e-05 (`server/`: forged filter, other repository and LFS → 404; josh and the upstream not published) |
| vue-filtree | main branch only | josh: p0-16 (all branches and tags served through a view; leak of an unmerged branch despite the cut; `@refs/heads/main` limits reading), p0-18 (the pinned address only advertises one reference); gateway: list of references and refusal of another reference, to be written (e2e-05: `server/` advertises all branches and tags, gap) |
| vue-filtree | Visibility rule | p0-06 (grant), p0-13 (last period only), p0-21 (masking of an old path), filters written by hand; automatic computation and cases deletion, rename, opening: to be written (task 2.5) |
| vue-filtree | Content of the view | p0-01, p0-02, p0-03, p0-14, p0-15, p0-17, p0-20 (hidden path without a trailing slash: same views and same identifiers); e2e-01 (six identities through `server/`, filter computed by the gateway, permissions of the head only) |
| vue-filtree | Mixed commit fully visible | p0-03 (observation); p0-21 (commit that became mixed after a move, message visible: observation) |
| vue-filtree | Served view consistent with the permissions computation | josh: p0-18 (view of a specific upstream commit through the pinned address, even if `main` advanced), p0-20 (with a cut in time: same identifiers, fast-forward); gateway: relay through the pinned address, to be written (tasks 1.2, 1.5, S.2); e2e-08 (`server/`: gap reproduced, content served with earlier rules) |
| vue-filtree | No object obtained by its identifier | p0-12; e2e-01 (through `server/`, hardened josh: refused); e2e-09 (josh launched as `server/README.md` says: served) |
| vue-filtree | Invalid permissions states in the history | to be written |
| vue-filtree | Fast-forward at the grant | p0-06, p0-14 |
| vue-filtree | Revocation | p0-08; p0-22 (restriction of a folder present since the beginning: forced update, volume received; measurement); e2e-04 (through `server/`, after the 5 s delay of the rules cache) |
| vue-filtree | Realignment of a copy after a rewrite | p0-22 (realignment without a local commit, with `pull --rebase`, with a patch; disk cleanup); documentation: to be written (task 10.4) |
| vue-filtree | New grant after a revocation | p0-13 (clone of an earlier period refused, "Diverging branches") |
| vue-filtree | Limit of the revocation on the client workstation | p0-08 (observation) |
| vue-filtree | File moved to an invisible path | josh: p0-21 (simple move, recreated file, combination with a grant and order of the bounds, two files, folder written file by file from the detection command, composed agent view, internal reorganization of a hidden folder without effect on the head identifier, existing copy, detection); chain, earlier file with the same name, destination folder closed later, already used repository with rename and merge before the migration, automatic computation: to be written (task 2.10) |
| vue-filtree | Undetected move | p0-21 (detection: rename with modification, deletion then addition, copy then deletion not detected); view: to be written (task 2.10) |
| vue-filtree | Linear history required for the cut | p0-06 (finding of the leak); 503 refusal, and merge prior to the migration without refusal: to be written (task 2.10) |
| vue-filtree | Stable commit identifiers | p0-09 |
| vue-filtree | Empty view | p0-13 (josh serves an empty repository, hence the refusal by the gateway); 403 refusal: to be written |
| vue-filtree | View impossible to compute or serve | to be written (technical cap of josh: task 6.7) |
| controle-push | Check before write | josh: p0-04, p0-07 (push through a view); gateway: assembly, to be written (task 1) |
| controle-push | Push options refused | josh: p0-18 (`-o force` erases a hidden commit, or replaces the whole history with a commit without a parent; options advertised to any client), p0-16 (`-o base=main` creates a branch); gateway: refusal, to be written |
| controle-push | Write on the checked head | josh: p0-18 (push through the pinned address accepted if `main` did not move, refused if it advanced by a visible or hidden commit), p0-20 (same guard with a cut in time); gateway: forwarding through the pinned address, to be written (tasks 1.2, 1.4) |
| controle-push | Fast-forward only | josh: p0-04, p0-18 (without pinning, a hidden commit arrived in the meantime becomes the parent); gateway: refusal, to be written |
| controle-push | main branch only | josh: p0-16 (push to another branch accepted, even through `@refs/heads/main`; tag refused); gateway: `branche` refusal, to be written |
| controle-push | Single refusal of unauthorized writes; Hidden content preserved | josh: p0-05 (write outside the view ignored, hidden content preserved); gateway: explicit refusal, to be written |
| controle-push | Paths close to a path of the repository refused | josh: p0-17 (file with the name of a hidden folder that overwrites it with `:exclude[::d/]`, ignored with `:exclude[::d]`; case: distinct folder); gateway: refusal, to be written |
| controle-push | Ambiguous names, symbolic links and submodules refused | josh: p0-17 (symbolic link transmitted as is; submodule silently ignored, `.gitmodules` transmitted); gateway: refusal, to be written |
| controle-push | Result of the push read back in the upstream repository | josh: p0-19 (push declared as failed yet written); gateway: reading back of the head, to be written |
| controle-push | Case variants of an existing path refused | josh: p0-17 (case: distinct folder); gateway: refusal, to be written |
| controle-push | All or nothing; A single reason per path; Isolated temporary repository; Linear history; Rights required to write; Hidden name guessable by whoever writes in the folder; Validation of the modified permission files; Same readers for all the paths of a commit; Different-readers reason without leak; Commit made only of moves (josh: p0-21, `git mv` pushed through a view, arrived in the upstream repository as an exact rename alone; gateway: to be written); Upstream repository refusal; Messages without leak; Size of a file limited as on GitHub; Size of a push limited as on GitHub; Large files and Git LFS not supported; Authors not checked | to be written (real thresholds of GitHub: task 7.8) |
| image-deployable | Hardened josh-proxy | josh: p0-12 (configuration of the suite); e2e-09 (launch documented by `server/README.md` not hardened: gap); in the image: to be written |
| image-deployable | Maintenance of josh's internal repository | josh: p0-19 (failure at the 17th push, at 34 packs; live repacking verified, same identifiers; `repack -a -d` without `--cruft` corrupts); gateway: automatic maintenance and more than 40 pushes in a row on an instance, to be written (task 8.5) |
| image-deployable | Repacking never concurrent with a push | josh: p0-19 (live repacking during clones only); during pushes: to be written (task 7.5) |
| image-deployable | No durable state | p0-09, p0-11 (josh alone); with the gateway: to be written |
| image-deployable | Confined upstream token | p0-10 (demonstration gateway); to be written for the real gateway |
| image-deployable | Content of the image (including the pinned git version); Unprivileged process; A single exposed port; Mandatory variables; Optional variables; Configuration error versus network outage; Liveness check endpoint; Readiness check endpoint; Served addresses; No caching of the responses; Minimal log | to be written |
| image-deployable | Write on main reserved to the gateway; Order of putting into service; Emergency procedure on the upstream repository | to be written (real test on a GitHub repository: task 10.7) |

## 14. Risks

| Risk | Effect | Countermeasure |
|---|---|---|
| The push assembly does not work as planned | the whole write check is to be revisited | task 1 first; fallback: the gateway writes into GitHub itself |
| Tying the served view and the write to the checked head commit | a right removed or a folder closed between the computation and the operation would pass with the previous rights | **means found** in josh: the address pinned on H serves the view of H and refuses a push if `main` moved (scenario 18, D20), also through a view cut in time (scenario 20). Remains the assembly in the gateway (task 1; for reading, task S.2): the gateway of `server/` still reads permissions and view separately, and the leak is reproduced (e2e scenario 08) |
| Accumulation of pack files in josh (32 at most) | every push fails on an instance at the 17th push after an empty start; reads continue | live repacking by the gateway with the verified command (section 3, scenario 19); never `git repack -a -d` without `--cruft`; test of more than 40 pushes in a row |
| josh serves all branches and tags, and an unmerged branch escapes the cut in time (scenario 16) | leak of hidden content and of content prior to a grant | pinned address (a single reference served); list of references built by the gateway |
| josh accepts a push to another branch, even through an address limited to `main` (scenario 16) | unchecked write in the upstream repository | `branche` refusal by the gateway; only `refs/heads/main` is forwarded |
| josh executes the client's push options: `-o force` erases hidden commits or the whole history (scenario 18); `-o base` creates a branch (scenario 16) | rewrite of the history of the upstream repository, loss of hidden content | no push option forwarded; a push that carries some is refused (D21) |
| A file pushed with the name of a folder overwrites it with its hidden content when the hidden path carries a trailing slash or the inclusion around an exclusion does not carry one (scenarios 17, 20) | loss of hidden content in the upstream repository | refusal by the gateway; hidden path without a trailing slash, visible path with one (D23) |
| A push declared as failed by josh is nevertheless written (scenario 19) | the person believes their push lost and redoes it, or believes refused a published change | result determined by reading back the upstream head (D22) |
| Direct write on GitHub (administrator who lifts the branch rule) | bypasses all checks: mixed commits, merges, invalid files | mandatory branch rule (D30, prerequisite no. 1); lifting only through the emergency procedure, observable afterwards in GitHub; second-line defense: D12, invalid file at the head → 503, merge after a bound → 503; check of the rule at startup to be studied (task 10.8) |
| The branch rule does not block everything (web interface, API, merge of a pull request) or requires a paid plan | direct write possible despite the prerequisite, or prerequisite impossible on the free plan | real test on a GitHub repository before putting into service (task 10.7) |
| Content already cloned after revocation | stays on the workstation | documented; disposable sandboxes for the agents |
| Message of a commit that became mixed after a restriction or a move, or made outside the gateway (residual case) | visible to all those who still read one of its paths | limit to be accepted (section 7); branch rule (D30); check at push for everything that goes through the gateway, against the readers of the moment |
| The filter grows with each file moved out of a folder an identity reads to a path it does not read (a folder of a thousand files = a thousand paths, for the whole history); an internal reorganization of a closed folder adds nothing | beyond the address length accepted by josh-proxy, view unavailable (503) for the concerned identities | measurement (task 6.8); no per-folder compaction in the MVP; failing that, compaction or `josh-core` afterwards |
| `:rev` bounds badly sorted by the algorithm | leak of old versions of a moved file, or of content prior to a grant (scenario 21) | mandatory sorting in history order (section 7); tests of task 2.10 |
| The filter chain grows with the grants | slower operations for a person who received many successive rights; beyond what josh accepts, view unavailable (503) for them | no fixed cap (D26); measurement (task 6.7); alert in the log beyond a threshold; `josh-core` afterwards |
| Without a cap, a folder admin makes everyone's filter grow by creating many folders with their own permissions, which count for the whole history | slower reads for everyone, even view unavailable (503) | measurement of josh's technical cap (task 6.7); monitoring of the number of folders with their own permissions and of the length of the filters; alert in the log beyond a threshold, without refusal |
| Push of nearly 2 GiB (GitHub's limit) received into `/tmp`, in memory on Cloud Run | saturated instance, simultaneous pushes or reads failing | no byte stored beyond 2 GiB; memory and temporary folder sized (prerequisite no. 7, task 7.7); refusal as early as possible during reception (goal, section 3) |
| One-hour identity token (`oidc`) | friction (sign-in again every hour) | sign-in page in the MVP; CLI built first (step E), renewal of the token by the CLI: question T12 |
| Identity provider down (public keys unreachable, external service stopped) | without a countermeasure, 401s would make `git` erase valid tokens | "unavailable" answer (HTTP 503), without fallback (D34); the tokens whose key is already in memory stay accepted |
| `dev` provider active on an instance reachable by others | anyone takes any identity, super-admin included, and reads or writes everything | never by default nor as a fallback, exact value required, warning at startup and in the log, documentation (D32, `identite` capability); refusal of relayed requests to be decided (T11) |
| "External call" provider (T10, option 2) badly secured, later | a third party that answers instead of the service chooses the identity | outside the MVP; authenticated https channel and bounded cache duration to be specified before opening it |
| Service token with write on the whole repository, the only identity exempted from the branch rule | a compromised instance can read and write everything, including rewriting `main` while bypassing the checks | minimal rights (a single repository), never logged nor forwarded, josh-proxy never exposed; one-hour token if T8 retains the GitHub application |
| Change of josh-proxy's behavior at an upgrade | leak or silent failure | version pinned by digest; suite replayed with `STRICT_OBSERVATIONS=1` before any upgrade |
| Change of the rename detection at an upgrade of git | moves found or matched differently, hence view identifiers changed (forced update for readers) or masking missed | git version pinned in the image; upgrade tested as a separate operation (task 2.11) |
| Performance on Cloud Run not measured | cold start or push too slow | dedicated measurement (task 8.7); thresholds of `docs/roadmap.md` |
| Reassigned email | the new person inherits the rights | remove from `.org/` at the departure; `sub` table afterwards |
| Typo in `.org/admins.yaml` | no real super-admin left | direct fix on GitHub by an administrator of the GitHub repository, following the emergency procedure (section 10) |
