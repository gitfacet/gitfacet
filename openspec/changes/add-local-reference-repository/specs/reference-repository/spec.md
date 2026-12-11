## ADDED Requirements

### Requirement: One commit per operation
Every operation SHALL be tied to exactly one commit X of `main`: the rights (rules, rights history, permission files, paths) MUST be computed at X, and the content served (read) or the base of the rebuilt commit (push) MUST be that same X. Rights computed at X MUST NOT be applied to content or to a base other than X. A rights decision is void as soon as the operation moves to another commit, and MUST be computed again there.

#### Scenario: read served at the commit of its rights
- **GIVEN** the served head is X and a new head X' is being loaded
- **WHEN** bob runs `git fetch`
- **THEN** his view is computed with the rules of X and served at X, never with the rules of X at X' or the reverse

#### Scenario: push after a refusal at a new head
- **GIVEN** carole's push was checked at X and GitHub refused its write because `main` is X'
- **WHEN** carole pushes again
- **THEN** every check runs with the rules, rights history, permission files and paths of X', never with those of X

### Requirement: Reference repository held by the gateway
The gateway SHALL keep, per served repository, a bare reference repository in its temporary folder, readable only by the gateway process, filled from the upstream repository with the upstream token at every start, and never served to a client nor named in a response or the log. Its loss SHALL have no functional consequence: it is rebuilt from the upstream repository. On any difference between the reference repository and the upstream repository, the upstream repository wins.

#### Scenario: start with an empty temporary folder
- **GIVEN** an instance that starts with an empty temporary folder
- **WHEN** it becomes ready
- **THEN** the reference repository holds the current head of `main` of the upstream repository, and `/ready` answered 503 until then

#### Scenario: upstream rewound outside the gateway
- **GIVEN** the served head is X and `main` is moved upstream to a commit that does not descend from X (emergency procedure)
- **WHEN** the next freshness check runs
- **THEN** the reference repository and the served head follow the upstream head, and the log carries an alert line without paths

### Requirement: Served head advances only with its rules
The served head SHALL switch from X to a new head X' only once X' is in the reference repository and its rules, rights history and paths are loaded; the switch MUST be atomic for readers. A read MUST NOT wait for the upstream repository nor for a rules load: until the switch it is served at X.

#### Scenario: reads during the load of a new head
- **GIVEN** 60 identities reading while the rules of a new head X' are being loaded
- **WHEN** they run `git ls-remote`
- **THEN** every read succeeds at X, none is refused with `git-acl: access rules unavailable`, and later reads are served at X'

### Requirement: Freshness check
The gateway SHALL check the head of `main` of the upstream repository at most every `GITACL_UPSTREAM_POLL_SECS` seconds (default 1, from 1 to 60), with one check in flight at most, fetching only the missing objects. A write made outside the gateway, including a right removal, MUST take effect within the check interval plus `GITACL_RULES_FAIL_SECS` (default 5): a detected head is served at most that long after its detection, otherwise "Rules of a new head that cannot be loaded" applies.

#### Scenario: right removed directly upstream
- **GIVEN** julien reads `rh/` and an administrator removes this right directly on GitHub (emergency procedure)
- **WHEN** julien runs `git fetch` 5 s later
- **THEN** his view no longer contains `rh/`

#### Scenario: checks do not grow with clients
- **GIVEN** an unchanged upstream head
- **WHEN** 20 identities run `git ls-remote` at the same time
- **THEN** the upstream repository receives at most one check per interval, and no other request

### Requirement: Rules of a new head that cannot be loaded
When the upstream head is X' and the rules of X' are not loaded `GITACL_RULES_FAIL_SECS` after its detection (load failed or still running), the gateway MUST stop serving the previous head after at most `GITACL_RULES_FAIL_SECS` (default 5): every Git operation gets 503, `/ready` answers 503, and the log carries an alert without paths, as `format-permissions` "Invalid permission files at the head of main" requires. Service SHALL resume by itself once a head whose rules load is served.

#### Scenario: invalid permission file written directly on GitHub
- **GIVEN** the served head is X and a commit with a broken `dev/.permissions` is written directly on GitHub (new head X')
- **WHEN** bob runs `git fetch` 10 s later
- **THEN** he gets HTTP 503 with the generic message, `/ready` answers 503, and the log carries `ALERT rules unavailable` without the file name

#### Scenario: slow rules load
- **GIVEN** a right of julien on `rh/` is removed directly on GitHub (new head X') and loading the rules of X' takes 20 s
- **WHEN** julien runs `git fetch` 6 s after the head was detected
- **THEN** he gets HTTP 503, never his old view of `rh/`, and reads resume at X' once the load ends

#### Scenario: fix written on GitHub
- **GIVEN** the gateway answers 503 because the rules of X' cannot be loaded
- **WHEN** a commit that fixes `dev/.permissions` becomes the head X''
- **THEN** the next check loads the rules of X'', reads and pushes are served again at X'' without restart, and `/ready` answers 200

### Requirement: No-op reads without upstream or josh call
A no-op command SHALL be answered from the served head held in memory and from the advertisement of the view at `(served head, filter)`, cached because it never changes. It MUST cause no request to the upstream repository and no request to josh-proxy once the view at that head has been advertised once.

#### Scenario: repeated no-op commands
- **GIVEN** u01 has an up-to-date clone and the upstream answers in 150 ms per request
- **WHEN** u01 runs `git ls-remote` three times and `git fetch` three times
- **THEN** no command makes a request to the upstream repository other than the periodic check, and the median duration is at most 1.0 s

### Requirement: josh-proxy reads the reference repository
In the all-in-one image, josh-proxy's upstream SHALL be an internal Git service of the gateway that serves the reference repository for reading only (`upload-pack`), listens on the container's local interface only, and requires a secret generated at each start, held in memory only. josh-proxy MUST NOT receive the upstream token and MUST NOT reach the upstream repository.

#### Scenario: josh-proxy isolated from GitHub
- **WHEN** clients clone, fetch and push through the gateway
- **THEN** the upstream repository only receives requests from the gateway itself, and josh-proxy's environment and requests carry no upstream token

#### Scenario: internal service refuses writes and outsiders
- **WHEN** a process of the container sends `git-receive-pack` to the internal service, or `git-upload-pack` without the secret
- **THEN** it receives 404 or 401 and the reference repository is unchanged

### Requirement: Reference repository isolated from pushed content
The temporary repository that receives a push MUST NOT borrow objects from the reference repository (`controle-push`, "Isolated temporary repository"): only the replay repository, which no client reaches, MAY borrow them. No request of a client SHALL obtain an object of the reference repository other than through its own view.

#### Scenario: object of a hidden folder cited in a push
- **GIVEN** bob knows the identifier of a file of `rh/direction/`, hidden for him
- **WHEN** he pushes a commit whose tree cites that identifier without sending the object
- **THEN** the push is refused for an incomplete pack, and nothing is written

### Requirement: Upstream outage
When the upstream repository does not answer, the gateway SHALL keep serving reads at the last served head for at most `GITACL_UPSTREAM_STALE_MAX_SECS` (default 900), then answer 503; pushes MUST be refused with the code `amont`, since their write cannot be confirmed; `/ready` SHALL answer 503 once no check succeeded for `GITACL_UPSTREAM_STALE_SECS` (default 30). Service SHALL resume at the first successful check, without restart.

#### Scenario: GitHub unreachable for two minutes
- **GIVEN** the served head is X
- **WHEN** the upstream stops answering for 2 min
- **THEN** reads succeed at X, pushes are refused with the code `amont` and nothing is written, `/ready` answers 503 after 30 s, and everything is back to normal after the first successful check

### Requirement: Synchronization after an accepted push
When the upstream repository accepts a push written by the gateway, the gateway SHALL update the reference repository to the written commit C, load the rules of C and switch the served head to C **before** answering the client. A right removed by that push therefore applies to the next request. If the rules of C cannot be loaded, the push MUST still be announced accepted, since it is on the upstream, and the served head follows "Rules of a new head that cannot be loaded".

#### Scenario: right removed through the gateway
- **GIVEN** carole, `admin` on `rh/`, removes julien from `rh/.permissions` and her push is accepted
- **WHEN** julien runs `git fetch` right after carole's `git push` returned
- **THEN** his view no longer contains `rh/`

### Requirement: Synchronization log
The gateway SHALL log one line per synchronization (heads before and after, cause: start, check, push, refusal; bytes fetched; duration) and one per push (X, C, result, time waited in the queue), without any path, file content, commit message or token.

#### Scenario: outside write detected
- **WHEN** a commit is written directly on GitHub
- **THEN** the log carries a synchronization line with the cause `check`, the two heads and the duration, and no path
