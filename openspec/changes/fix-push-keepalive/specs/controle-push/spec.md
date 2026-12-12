## ADDED Requirements

### Requirement: Push keepalive interval
Once the body of a push is fully received and the client negotiated side-band, if its processing lasts longer than `GITACL_PUSH_KEEPALIVE_SECS` (default 5; 0 disables), the gateway SHALL start an HTTP 200 response and send Git's empty side-band packet `0005\x01` at once and then at each interval, until the final status. The packet MUST carry no data. Any value from 1 to 8 meets `load-robustness` "Push keepalive" (data at least every 10 s), leaving two seconds for timer scheduling.

#### Scenario: long push with the default setting (H1)
- **GIVEN** the default setting and an upstream that holds its answer to the write for 25 s
- **WHEN** u01 runs `git push`
- **THEN** a keepalive packet arrives about every 5 s, so the client never waits 10 s without data, the push succeeds, and git prints no error line

### Requirement: Whole response without keepalive
A push that ends within the keepalive interval, a push from a client that did not negotiate side-band, and every push when `GITACL_PUSH_KEEPALIVE_SECS` is 0 MUST keep their whole response: same HTTP status and body as without keepalive. Refusals decided before the end of the body read (401, 403, 404, 413, 429, 503 of the push permit, pre-flight answer) MUST be unchanged.

#### Scenario: push without side-band
- **GIVEN** a push whose processing lasts longer than the interval, from a client that did not request `side-band-64k`
- **WHEN** the processing fails
- **THEN** the response is the same HTTP error, with the same body, as before this change, and no keepalive is sent

#### Scenario: keepalive disabled
- **GIVEN** `GITACL_PUSH_KEEPALIVE_SECS=0`
- **WHEN** a push takes longer than 5 s
- **THEN** no keepalive is sent and the response is whole, as before this change

### Requirement: HTTP code of an error decided after the push body
Any requirement that imposes an HTTP code for an error decided after the pushed content is fully read SHALL be met, once the push response has started with keepalive packets, by a failed update in the Git status carrying the same fixed explanation. Until the response has started, the imposed HTTP code MUST still be answered. The requirements concerned are listed in this change's `design.md`.

#### Scenario: view impossible to compute during a long push
- **GIVEN** a push sending keepalives, whose view cannot be computed for a technical reason (`vue-filtree`, "View impossible to compute or to serve")
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: view unavailable: contact a super-admin)` and exits with code 1

#### Scenario: rules become invalid during a long push
- **GIVEN** a push sending keepalives, whose permission files at the tip are invalid (`format-permissions`, "Invalid permission files at the head of main")
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: access rules unavailable)` and exits with code 1

#### Scenario: read right lost during a long push
- **GIVEN** a push sending keepalives, by an identity left without any visible path at the tip (`vue-filtree`, "Empty view")
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: no access to this repository)` and exits with code 1

#### Scenario: same error before the response started
- **GIVEN** a push whose view cannot be computed, found before the keepalive interval
- **WHEN** the gateway answers
- **THEN** the answer is HTTP 503 with the fixed message, as `vue-filtree` requires

### Requirement: Errors after the push response has started
An error found after a push response has started MUST be sent in the Git status as a failed update of the branch (`ng`, or band 3 without `report-status`), so that `git push` exits with a non-zero code. The message MUST be the fixed `git-acl: ` line of that error, or `git-acl: Git server unavailable` for anything else; no upstream or josh-proxy text SHALL reach the client.

#### Scenario: upstream unavailable after the response started
- **GIVEN** a push with side-band whose rules read takes longer than the interval, then fails
- **WHEN** etienne runs `git push`
- **THEN** git receives keepalives, then `ng refs/heads/main git-acl: Git server unavailable`, prints `! [remote rejected] HEAD -> main (git-acl: Git server unavailable)` and exits with code 1

#### Scenario: interrupted stream
- **GIVEN** a push response that started with keepalives
- **WHEN** the connection is cut before the final status
- **THEN** `git push` fails with a non-zero code and never reports the branch as updated

### Requirement: Push outcome after keepalives
After keepalives, the accepted, refused and unknown outcomes of a push MUST be sent with the same Git status as without keepalive. A failure of the processing itself MUST give the "push outcome unknown" status and be counted as an error.

#### Scenario: refused push after keepalives
- **GIVEN** a push refused by the permission rules whose processing lasts longer than the interval
- **WHEN** the final status is sent
- **THEN** it is byte for byte the status the client would have received without keepalive

### Requirement: Keepalive does not extend a push
The keepalive MUST NOT add any wait, retry or deadline to a push, and the push permit SHALL be held until its result, as before. During a shutdown drain, keepalives SHALL continue until the push ends or the drain deadline cuts the stream; the drain SHALL also wait, within the same deadline, for pushes still running without a connection.

#### Scenario: shutdown during a long push
- **GIVEN** a push sending keepalives when the gateway receives SIGTERM
- **WHEN** the push is still running at the end of `GITACL_DRAIN_SECS`
- **THEN** keepalives are sent until that deadline, then the stream is cut and `git push` fails

### Requirement: Client gone during a streamed push
When a streamed push response is dropped (client gone, end of the shutdown drain) before the upstream write has started, the processing MUST stop as a dropped request did before this change. Once the write has started, the processing SHALL run to its outcome (write, then read-back of `main`) within its existing time limits, keep its push permit until then, and log the outcome with fixed text and the workspace identifier. The choice between the two MUST be a single atomic decision: a dropped response and the start of the write never both take effect, and one of them always does. A processing that fails (panic) MUST be logged with fixed text and the workspace identifier, never with the panic's message, and counted as an error.

#### Scenario: client gone before the write
- **GIVEN** a push response that started with keepalives, still checking the push
- **WHEN** the client closes the connection
- **THEN** the processing stops, its temporary repository is removed and its push permit is released

#### Scenario: client gone during the write
- **GIVEN** a push response that started with keepalives, whose upstream write has started
- **WHEN** the client closes the connection
- **THEN** the processing goes on to its outcome, logs `push finished after its response was dropped` with the workspace and the outcome (`accepted`, `refused`, `unknown` or `error`), then releases its push permit

#### Scenario: client gone at the instant the write starts
- **GIVEN** a push response that started with keepalives, whose processing is about to start the upstream write
- **WHEN** the client closes the connection at that same instant
- **THEN** either the write is never started and the processing stops, or the write starts and the processing goes on to its logged outcome; never a write followed by an abort

#### Scenario: processing fails after the client left
- **GIVEN** a push response dropped after its upstream write started
- **WHEN** the processing panics
- **THEN** it logs `push processing task failed: outcome unknown` with the workspace, then `push finished after its response was dropped` with outcome `unknown`, releases its push permit, and `push.run` is recorded as `error`
