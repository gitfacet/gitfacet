## ADDED Requirements

### Requirement: Push admission before any read
A `POST git-receive-pack` SHALL go through the push rate limit, then take a push permit, as soon as the identity and the workspace are known: before any call to josh-proxy, any read of the tip, the rules or the identity's name, and before its body is read. An admitted push MUST still be checked in full against a tip read during the push (requirement "Check before write"), and an identity without write access goes through the same admission.

#### Scenario: identity absent from the directory
- **GIVEN** `GITACL_MAX_CONCURRENT_PUSHES=1`, the rules at the known tip in memory, and an authenticated identity absent from `.org/users.yaml`
- **WHEN** it sends push requests and pre-flight requests in a loop
- **THEN** each gets the same HTTP 403 as a read, before the rate limit and the permit, and a member's push is processed

#### Scenario: push permit taken (D1)
- **GIVEN** one push permit, held by a push whose upstream write takes 30 s and has moved the tip
- **WHEN** 8 other identities push 3 times each
- **THEN** each gets HTTP 503 with `Retry-After: 15` in less than 1 s, without any tip read, and the holding push succeeds

### Requirement: Directory check at admission
When the rules at the tip last read are in memory, an identity absent from `.org/users.yaml` (or whose name belongs to another account) MUST receive the same HTTP 403 as for a read, before the rate limit and the permit. Admission MUST NOT load the rules: if they are not in memory, the directory check happens after the josh lease, as for any request.

#### Scenario: rules not in memory
- **GIVEN** no tip read since startup
- **WHEN** an identity absent from the directory pushes
- **THEN** admission loads nothing, and the request gets HTTP 403 from the directory check made after the josh lease

### Requirement: Push rate limit per identity
Per workspace and identity (issuer and subject), at most `GITACL_PUSHES_PER_MINUTE` push requests SHALL be admitted per sliding minute (default 6, unlimited with `dev` unless set). Only push requests are counted; the push advertisement and Git's pre-flight request (declared length 4) are checked, not counted. Beyond the limit, the request MUST be refused with HTTP 429 and `Retry-After` set to the seconds until a slot frees, without taking a permit.

#### Scenario: rate limit before the permit
- **GIVEN** `GITACL_PUSHES_PER_MINUTE=1` and bob, who pushed once in the last minute
- **WHEN** bob pushes again, then alice pushes
- **THEN** bob gets HTTP 429 with a `Retry-After` between 1 and 60 without taking a permit, git shows him the `rate-limit` refusal line, and alice's push is processed

### Requirement: Push permit refusal
At most `GITACL_MAX_CONCURRENT_PUSHES` pushes SHALL be processed at the same time. Beyond, the request MUST be refused with HTTP 503 and `Retry-After: 15`. Git's pre-flight request (declared length 4) only checks access and MUST NOT take a permit; its body is capped at 4 bytes and MUST be exactly `0000`.

#### Scenario: one permit
- **GIVEN** `GITACL_MAX_CONCURRENT_PUSHES=1` and a push in progress
- **WHEN** another identity pushes
- **THEN** it gets HTTP 503 with `Retry-After: 15`, while a pre-flight request from the same identity is answered HTTP 200
