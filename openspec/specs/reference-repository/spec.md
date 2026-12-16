# reference-repository — specification

## Purpose
Defines the gateway's local bare reference repository, shared upstream `ls-refs` branch-snapshot checks, atomic served-head switching tied to permission-rules loading, the loopback read-only Git service used by `josh-proxy`, upstream outage and envelope thresholds, and per-workspace isolation.

## Requirements

### Requirement: One commit per operation
Every operation SHALL be tied to one commit X of the target branch per Git HTTP request so that rights decisions never lag behind served content or the write base. The #90 `main` behavior is the default-branch specialization; branch B uses H_B and its own first-parent history:
- For an advertisement (`GET info/refs`), the advertised view and its rights MUST both be computed at the head X announced by that request's upstream head check.
- For a push (`POST git-receive-pack`), every check and the base of the rebuilt commit MUST both be computed at the head X checked upstream when acquiring the per-repository write lock.
- For a pack transfer (`POST git-upload-pack`), the transfer MUST be authorized under the rights of its own head check X': if `X' == X` (the previously advertised head) or no permission file changed between X and X' (so effective rights at X' are identical to X), the advertised view at X MAY be served per `"Upload served under the rights of its check"`; if any permission file changed between X and X', rights computed at X are void and MUST be recomputed at X' (refusing any object no longer in the view at X' with retryable HTTP 503).
Rights computed at X MUST NEVER be applied to content or a write base whose effective rights differ from X.

#### Scenario: read served at the commit of its rights
- **GIVEN** GitHub announces a new head X' to bob's action while the gateway still serves X
- **WHEN** bob runs `git fetch`
- **THEN** his view is computed with the rules of X' and served at X', never at X nor with the rules of X

#### Scenario: push after a refusal at a new head
- **GIVEN** carole's push was checked at X and GitHub refused its write because `main` is X'
- **WHEN** carole pushes again
- **THEN** every check runs with the rules, rights history, permission files and paths of X', never with those of X

### Requirement: Reference repository held by the gateway
The gateway SHALL keep, per served repository, a bare reference repository under its reference directory (`<GITACL_REFERENCE_DIR>/<tenant>.git`, mode `0700`, readable only by the unprivileged gateway process: defaulting to `<GITACL_STATE_DIR>/reference/<tenant>.git` in stateless OSS, or stored at `/cache/reference/<tenant>.git` on the encrypted-at-rest Railway Volume mounted at `/cache` in SaaS #119, separate from `/cache/josh` and ephemeral `GITACL_STATE_DIR=/tmp/git-acl`), and never served to a client nor named in a response or the log. At each startup, before `/ready` returns 200, the gateway SHALL either build the bare copy from GitHub (if missing, empty, or invalid) or re-synchronize and strictly reset its refs (including every `refs/heads/*` head) against GitHub with the upstream token, so warm Volume state may shorten startup without ever trusting an unverified local head. Its loss SHALL have no functional consequence: it is rebuilt from the upstream repository. On any difference between the reference repository and the upstream repository, the upstream repository wins.

#### Scenario: start with an empty state directory
- **GIVEN** an instance that starts with an empty reference directory (or cold Volume)
- **WHEN** it becomes ready
- **THEN** the reference repository holds the current head of `main` of the upstream repository, and `/ready` answered 503 until then

#### Scenario: upstream rewound outside the gateway
- **GIVEN** the served head is X and `main` is moved upstream to a commit that does not descend from X (emergency procedure)
- **WHEN** the next action checks the upstream head
- **THEN** the reference repository and the served head follow the upstream head, and the log carries an alert line without paths

### Requirement: Served head advances only with its rules
The served head SHALL switch from X to a new head X' only once X' is in the reference repository and its rules, rights history and paths are loaded; the switch MUST be atomic. A rules load SHALL happen only if a permission file (any `.permissions` file and any file under `.org/`, deliberately wider than the subset validated by `format-permissions`) changed between X and X'. An action whose head check announced X' MUST wait for the switch and be served at X', never at X.

#### Scenario: reads during the load of a new head
- **GIVEN** the rules of a new head X' are being loaded
- **WHEN** 60 identities run `git ls-remote`
- **THEN** every read is served at X' once the load ends, none is served at X, and none is refused with `git-acl: access rules unavailable` if the load ends within `GITACL_RULES_FAIL_SECS`

#### Scenario: new head without permission change
- **GIVEN** a new head X' that changes no permission file
- **WHEN** bob runs `git fetch`
- **THEN** he is served at X' without any rules load

### Requirement: Head check on every action
Each Git HTTP request that serves repository data SHALL start with one shared head check of the upstream `refs/heads/*` snapshot by the Git protocol (one or two HTTP requests, task 3.2b), started after the request arrived — specifically:
- `git ls-remote` and a no-change `git fetch` (whose client view is already up to date, so Git sends only `GET info/refs?service=git-upload-pack` and no `POST git-upload-pack`) perform **one** head check.
- A `git fetch` that transfers objects sends `GET info/refs?service=git-upload-pack` and then `POST git-upload-pack`, performing **two** head checks (one at each Git HTTP request).
- A `git push` performs **two** head checks: one at arrival of `GET info/refs?service=git-receive-pack` to serve its push advertisement, and a second for `POST git-receive-pack` when it takes the per-repository write lock (establishing `X` for checks and replay).
Simultaneous requests SHALL share the next check, one in flight per repository. If the head moved, only missing objects SHALL be fetched. No request MUST be served at a head older than its check announced.

#### Scenario: right removed directly upstream
- **GIVEN** julien reads `rh/` and an administrator removes this right directly on GitHub (emergency procedure)
- **WHEN** julien runs `git fetch` right after
- **THEN** his view no longer contains `rh/`

#### Scenario: checks shared between simultaneous actions
- **GIVEN** an unchanged upstream head answering in 150 ms per request
- **WHEN** 20 identities run `git ls-remote` at the same time
- **THEN** the upstream repository receives at most two head checks and no other request

### Requirement: Upload served under the rights of its check
A pack transfer (`git-upload-pack`) SHALL be served only if the rights at the head of its own branch check, made at the start of the request, still allow it; a head change during the sending MUST NOT interrupt it: same head, or no permission file changed since the advertised head, served; otherwise the view is recomputed at the new head and a request for objects no longer in it MUST be refused with a retryable error. Only the advertised view tip MAY be requested; any other identifier MUST be refused.

#### Scenario: right removed between the advertisement and the transfer
- **GIVEN** julien's `git fetch` received the advertisement of his view with `rh/` at X
- **WHEN** his right on `rh/` is removed directly on GitHub before his pack request
- **THEN** the pack request gets HTTP 503 with `git-acl: view changed, retry the command`, nothing of `rh/` is sent, and his next `git fetch` gets the view without `rh/`

#### Scenario: new head without permission change before the transfer
- **GIVEN** julien received the advertisement at X, then a commit that changes no permission file becomes the head
- **WHEN** his pack request arrives
- **THEN** the pack is served

#### Scenario: object requested by identifier
- **WHEN** bob requests an object identifier that is not the view tip advertised to him
- **THEN** the request is refused and nothing is sent

### Requirement: Rules of a new head that cannot be loaded
Rule-loading failures follow branch-scoped isolation so a broken non-default branch never takes `/ready` or healthy branches down, while `default_branch` remains fail-closed:
- **Default branch (`default_branch`)**: An action whose check announced a new `default_branch` head `X'` SHALL wait for the fetch of `X'` and, if a permission file changed, the load of its rules, at most `GITACL_RULES_FAIL_SECS=15` in all; if the load fails deterministically (`RulesError::Invalid`, `ViewError::Period`, `ViewError::NonLinear`) or times out, the action gets HTTP 503 with the generic message (or, for a `git-receive-pack` push where `#85` keepalive has already opened HTTP 200, a failed side-band Git status carrying that generic message), MUST never be served with old rules of `X`, `/ready` SHALL answer `503`, and the log SHALL carry `ALERT rules unavailable` without paths. Service resumes automatically once a valid `default_branch` head loads.
- **Non-default branch (`B != default_branch`)**: If a non-default branch `B` fails deterministically (`RulesError::Invalid`, `ViewError::Period`, `ViewError::NonLinear`), the gateway MUST isolate the failure to `B` — omitting `B` from advertisements, refusing `git-receive-pack` requests explicitly targeting `B` with generic HTTP 503 (or a failed side-band Git status after keepalive), logging `ALERT branch rules unavailable` without paths or identities, and keeping `/ready` at `200` with all healthy branches served.
- **Transient failures (`RulesError::Unavailable`, `UpstreamDenied`, or load timeout exceeding `GITACL_RULES_FAIL_SECS=15`)**: remain request-level 503/502 outcomes and MUST never fall back to stale rules of `X`.

#### Scenario: invalid permission file written directly on GitHub
- **GIVEN** a commit with a broken `dev/.permissions` is written directly on GitHub (new head X')
- **WHEN** bob runs `git fetch`
- **THEN** he gets HTTP 503 with the generic message, `/ready` answers 503, and the log carries `ALERT rules unavailable` without the file name

#### Scenario: slow rules load
- **GIVEN** a right of julien on `rh/` is removed directly on GitHub (new head X') and loading the rules of X' takes 20 s
- **WHEN** julien runs `git fetch`
- **THEN** his `git fetch` waits 15 s then gets HTTP 503, never his old view of `rh/`, and his next fetch after the load is served at X'

#### Scenario: fix written on GitHub
- **GIVEN** the gateway answers 503 because the rules of X' cannot be loaded
- **WHEN** a commit that fixes `dev/.permissions` becomes the head X''
- **THEN** the next action loads the rules of X'', reads and pushes are served again at X'' without restart, and `/ready` answers 200

#### Scenario: invalid permission file on a non-default branch keeps readiness 200
- **GIVEN** a commit with a broken `dev/.permissions` is written directly on GitHub to `feat/broken`, while `main` is healthy
- **WHEN** bob runs `git ls-remote` or `git fetch`, sends `git-receive-pack` targeting `feat/broken`, and `/ready` is polled
- **THEN** `feat/broken` is omitted from reads while `main` remains served, the push targeting `feat/broken` gets generic 503, the log carries `ALERT branch rules unavailable` without paths, and `/ready` stays `200`

### Requirement: No-op reads with one upstream check and no josh call
A no-op command (`git ls-remote`, or a no-change `git fetch` whose client view is already up to date so Git sends only `GET info/refs?service=git-upload-pack` and no `POST git-upload-pack`) makes one Git HTTP request serving repository data and therefore SHALL make **one** head check in all, shared when requests are simultaneous, and be answered from the advertisement of the view at `(head, filter)`, cached because it never changes. It MUST cause no request to josh-proxy once the view at that head has been advertised once.

#### Scenario: repeated no-op commands
- **GIVEN** u01 has an up-to-date clone and the upstream answers in 150 ms per request
- **WHEN** u01 runs `git ls-remote` three times and `git fetch` three times
- **THEN** each command sends only `GET info/refs?service=git-upload-pack`, makes one head check and no request to josh-proxy, and the median duration is at most 0.6 s (settled; task 3.10 verifies)

### Requirement: josh-proxy reads the reference repository
In the all-in-one image, josh-proxy's upstream SHALL be an internal Git service of the gateway that serves each reference repository for reading only (`upload-pack`), listens on the container's local interface only, and requires a per-`(workspace, repository)` random secret generated at startup and held in memory only (`Authorization: Basic` forwarded through `josh-proxy --require-auth` per request, bound strictly to the requested repository path so one repository's credential cannot read another). josh-proxy MUST NOT receive the upstream token and MUST NOT reach the upstream repository.

#### Scenario: josh-proxy isolated from GitHub
- **WHEN** clients clone, fetch and push through the gateway
- **THEN** the upstream repository only receives requests from the gateway itself, and josh-proxy's environment and requests carry no upstream token

#### Scenario: internal service refuses writes and outsiders
- **WHEN** a process of the container sends `git-receive-pack` to the internal service, or `git-upload-pack` without a valid secret matching that repository
- **THEN** it receives 404 or 401/403 and the reference repository is unchanged

### Requirement: Reference repository isolated from pushed content
The temporary repository that receives a push MUST NOT borrow objects from the reference repository (`controle-push`, "Isolated temporary repository"): only the replay repository, which no client reaches, MAY borrow them. No request of a client SHALL obtain an object of the reference repository other than through its own view.

#### Scenario: object of a hidden folder cited in a push
- **GIVEN** bob knows the identifier of a file of `rh/direction/`, hidden for him
- **WHEN** he pushes a commit whose tree cites that identifier without sending the object
- **THEN** the push is refused for an incomplete pack, and nothing is written

### Requirement: Upstream outage
A head check MUST end within `GITACL_HEAD_CHECK_SECS=3`. When it fails or times out, every action waiting for a check MUST be refused at once, without starting its own, with HTTP 503, `Retry-After: 30` and `git-acl: upstream unavailable, retry in 30 s` — or, for a `git-receive-pack` push where `#85` keepalive has already opened the HTTP 200 response while taking the write lock, a failed side-band Git status carrying that same fixed line `git-acl: upstream unavailable, retry in 30 s` (never `upstream`) — without serving an older head. Exception: the read-back after a write ends in "push outcome unknown" (`controle-push`), never a refusal. Service SHALL resume at the first successful check.

#### Scenario: GitHub unreachable for two minutes
- **WHEN** the upstream stops answering for 2 min
- **THEN** every read gets HTTP 503 with `Retry-After: 30` and the fixed message, every push gets that HTTP 503 before keepalive or a failed side-band Git status carrying that fixed message once `#85` keepalive has opened HTTP 200, nothing is written, and the first action after GitHub is back is served normally

#### Scenario: GitHub stops answering without closing the connection
- **GIVEN** the upstream accepts connections but never answers
- **WHEN** bob runs `git fetch`
- **THEN** he gets HTTP 503 with the fixed message in under 4 s, and so does alice, whose `git fetch` arrived while that check was in flight

#### Scenario: outage right after a write
- **GIVEN** GitHub received bob's write, then stops answering before the read-back
- **WHEN** the gateway cannot read the head back
- **THEN** bob's `git push` ends with `push outcome unknown`, not a refusal

### Requirement: Synchronization after an accepted push
When the upstream repository accepts a push written by the gateway, the gateway SHALL update the reference repository to the written commit C on the target branch, load the rules of C and switch the served head to C **before** answering the client. A right removed by that push therefore applies to the next request. If the rules of C cannot be loaded, the push MUST still be announced accepted, since it is on the upstream, and the served head follows "Rules of a new head that cannot be loaded".

#### Scenario: right removed through the gateway
- **GIVEN** carole, `admin` on `rh/`, removes julien from `rh/.permissions` and her push is accepted
- **WHEN** julien runs `git fetch` right after carole's `git push` returned
- **THEN** his view no longer contains `rh/`

### Requirement: Synchronization log
The gateway SHALL log one line per synchronization (heads before and after, cause: start, action, push, refusal; bytes fetched; duration) and one per push (X, C, result, time waited in the queue), without any path, file content, commit message or token.

#### Scenario: outside write detected
- **WHEN** a commit is written directly on GitHub
- **THEN** the next action's check logs a synchronization line with the cause `action`, the two heads and the duration, and no path

### Requirement: Performance guaranteed within a declared envelope
The reference repository SHALL always be on, in every image. Stage 1 SHALL use one vertically scaled Railway `gateway` on the persistent Railway Volume from #119, with no Hetzner VM topology. Within the declared envelope of at most 2 GiB packed repository size, 200,000 files at the head, 200 identities and 500 grants in permission files, 100 simultaneous clients, and 6 pushes per minute per repository, the gateway SHALL meet these settled budgets: no-op at most 0.6 s, 20 simultaneous no-op reads within 2 s, accepted push p95 at most 15 s excluding queue wait, and ready at most 3 min after start. Measurements in task 3.10 verify the values against the envelope.

#### Scenario: no-op budget inside the envelope
- **GIVEN** a repository of 1.3 GiB and 155,000 files and an upstream answering in 150 ms per request
- **WHEN** u01 runs `git ls-remote` ten times
- **THEN** the median duration is at most the settled budget of 0.6 s

#### Scenario: simultaneous reads inside the envelope
- **WHEN** 20 identities run `git ls-remote` at the same time against that repository
- **THEN** all succeed within the settled budget of 2 s

### Requirement: Resource threshold
A repository for which the instance lacks, at start or when the repository is activated, the disk (2 × size + 2 GiB) or the memory to hold its reference repository MUST NOT be served: once the caller has been authenticated (`401` otherwise) and resolved to an authorized served repository, its requests get 503 with `git-acl: instance capacity reached for this repository`, the log carries `ALERT capacity` with the needed and free amounts, and the other repositories keep being served. Unknown, unauthorized, or hidden repository paths MUST still receive an indistinguishable `404`, never `503`.

#### Scenario: unauthorized or unknown repository hides capacity state
- **GIVEN** an existing served repository failed the resource threshold check (or a path does not exist)
- **WHEN** an authenticated caller who is not allowed to resolve that repository requests it
- **THEN** the response is HTTP 404 (indistinguishable from an unknown repository), never 503

#### Scenario: no room for a new repository
- **GIVEN** a hosted instance whose free disk is below 2 × size + 2 GiB for a new workspace's repository
- **WHEN** that workspace is activated
- **THEN** its requests get 503, the log carries `ALERT capacity`, and the other workspaces keep being served

#### Scenario: memory short
- **GIVEN** the instance's memory cannot hold the rules and caches of one more repository
- **WHEN** that repository is activated
- **THEN** it is not served, with the same 503 and `ALERT capacity`

### Requirement: Guarantee threshold
A repository or a load outside the declared envelope while resources suffice SHALL keep being served, the budgets no longer applying: the log carries `ALERT envelope` with the value and the limit (at most hourly), the state is readable on `GET /status` (`image-deployable` "Operator status"), and each push prints `remote: git-acl: repository outside the declared envelope: durations not guaranteed`.

#### Scenario: repository larger than the envelope
- **GIVEN** an envelope limit of 2 GiB, a repository of 2.5 GiB and enough disk and memory
- **WHEN** bob fetches then pushes
- **THEN** both succeed, his push prints the fixed warning line, and the log carries `ALERT envelope` with 2.5 GiB and 2 GiB

#### Scenario: load above the ceiling
- **WHEN** more Git requests are in flight than `GITACL_MAX_CONNECTIONS=150` (the envelope's 100 clients, 8 pushes, margin), `/ready` and `/healthz` not counted
- **THEN** the extra ones get 503 with `Retry-After` in under 1 s instead of waiting, and the others are served

### Requirement: Workspace isolation
Each workspace SHALL have its own reference repository (mode `0700`), filled and updated only with that workspace's upstream token, sharing no object with another one. Each `(workspace, repository)` SHALL carry its own in-memory internal secret on `Authorization: Basic` for the internal read-only Git service, which MUST enforce credential-to-path matching on every request so neither a direct loopback caller nor a `josh-proxy` request carrying workspace A's credential can read workspace B's reference repository.

#### Scenario: two workspaces
- **GIVEN** workspaces A and B on one hosted instance, and an object identifier that exists only in B
- **WHEN** a member of A requests it, directly or through josh-proxy's route for A (or sends A's internal credential to B's internal route)
- **THEN** the request is refused and nothing of B is sent


### Requirement: Branch snapshot and all-head synchronization
The reference repository SHALL obtain one shared upstream `ls-refs` response with `ref-prefix refs/heads/`, parse a `BranchSnapshot` (`BTreeMap<String, String>` of branch name to lower-case 40-hex commit), and synchronize all heads with `+refs/heads/*:refs/heads/*`, `--prune`, and `--no-tags`. Tags and non-head namespaces MUST remain absent. A malformed snapshot, duplicate branch with conflicting OIDs, missing default branch, or `GITACL_MAX_BRANCHES` overflow MUST fail safely before advertising any partial result. The upstream snapshot remains authoritative after rewinds and deletions.

#### Scenario: feature branches mirror without tags
- **GIVEN** the upstream has `main`, `feat/x`, and tag `v1`
- **WHEN** the shared head checker synchronizes the tenant
- **THEN** `BranchSnapshot` contains `main` and `feat/x`, the bare mirror has both `refs/heads/*`, and no `refs/tags/v1` is fetched

#### Scenario: deletion is pruned
- **GIVEN** `feat/x` was present in the local mirror and is absent from a later upstream snapshot
- **WHEN** synchronization completes
- **THEN** `refs/heads/feat/x` is pruned locally before the snapshot is published

### Requirement: Branch-count envelope
The reference repository SHALL enforce `GITACL_MAX_BRANCHES`, default `200`, before publishing a snapshot. A repository with at most `50` heads MAY be inside the declared envelope. Above `50` and at or below `GITACL_MAX_BRANCHES` (including `branches == 200`), it remains served with `ALERT envelope`, `/status` counters, and the fixed push notice so reads, updates to existing branches, and repository admin deletions stay operational. Strictly above `GITACL_MAX_BRANCHES` (`branches > GITACL_MAX_BRANCHES`, reachable only via external upstream writes because gateway creations stop before reaching the ceiling), it returns a generic capacity or rules-unavailable `503` without exposing the branch list.

#### Scenario: 51 to 200 branches remain served with envelope alert
- **GIVEN** the upstream snapshot has 60 heads (above 50 and within `GITACL_MAX_BRANCHES=200`)
- **WHEN** a client fetches or pushes and `/status` is queried
- **THEN** reads and writes remain operational with `ALERT envelope`, `/status` `envelope_exceeded`, and the fixed push notice

#### Scenario: more than GITACL_MAX_BRANCHES returns 503 without leaking names
- **GIVEN** 201 heads were written externally upstream with default `GITACL_MAX_BRANCHES=200`
- **WHEN** a client runs `git ls-remote`
- **THEN** the gateway returns generic HTTP `503` without exposing any branch list

### Requirement: Branch-aware internal service
The #90 loopback read-only Git service SHALL serve all synchronized `refs/heads/*` for Josh reads while preserving workspace/repository credential-to-path matching, mode `0700`, no upstream token in Josh, and no receive-pack endpoint. A client-facing request MUST still be authorized against a branch-local view before any object is sent.

#### Scenario: loopback serves synchronized feature branches with workspace isolation
- **GIVEN** synchronized `main` and `feat/x` in workspace A
- **WHEN** loopback `josh-proxy` requests `feat/x` with workspace A's internal credential
- **THEN** objects are served, whereas a `receive-pack` request or a cross-workspace credential is refused

### Requirement: Multi-want upload staging
A multi-want upload with at least two distinct `(H, F)` pairs SHALL use a fresh `0700` bare repository below `state_dir/uploads/`, with no alternates to the reference repository. It SHALL fetch each pinned pair through loopback Josh, verify each requested tip with `rev-parse`, and serve `git upload-pack --stateless-rpc` with the hardened configuration described in the design. The staging directory MUST be removed by the upload supervisor when the stream ends, times out, or when `HoldSession`/`ChildUploadStream` is dropped, including cancellation and disconnect.

#### Scenario: two distinct branch views stage in isolated 0700 directory and clean up
- **GIVEN** a `POST git-upload-pack` wants both `main` and `feat/x` tips with distinct `(H, F)` pairs
- **WHEN** the gateway fetches both pairs via loopback Josh into `state_dir/uploads/` with no alternates and serves `git upload-pack --stateless-rpc`
- **THEN** both requested tips are verified via `rev-parse` and the staging directory is deleted on completion or client disconnect
