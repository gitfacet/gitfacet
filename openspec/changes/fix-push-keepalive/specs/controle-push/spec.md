## ADDED Requirements

### Requirement: Push keepalive
Once the body of a push is fully received and the client negotiated side-band, if its processing (rights check, rebuild, upstream write, read-back of `main`) lasts longer than `GITACL_PUSH_KEEPALIVE_SECS` (default 5; 0 disables), the gateway SHALL start an HTTP 200 response and send Git's empty side-band packet `0005\x01` at once and then at each interval, until the final status. The packet MUST carry no data.

#### Scenario: long push (H1)
- **GIVEN** an upstream that holds its answer to the write for 25 s
- **WHEN** u01 runs `git push`
- **THEN** the client never waits more than 7 s without data, the push succeeds, and git prints no error line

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
After keepalives, the accepted, refused and unknown outcomes of a push MUST be sent with the same Git status as without keepalive. A failure of the processing itself MUST give the "push outcome unknown" status.

#### Scenario: refused push after keepalives
- **GIVEN** a push refused by the permission rules whose processing lasts longer than the interval
- **WHEN** the final status is sent
- **THEN** it is byte for byte the status the client would have received without keepalive

### Requirement: HTTP 503 after a started push response
Where "Invalid permission files at the head of main" (`format-permissions`) or "Configuration error versus network outage" (`image-deployable`) requires an HTTP 503 for a Git request, a push whose response has already started with keepalive packets MUST instead receive a failed update in its Git status with the fixed message of that 503.

#### Scenario: rules become invalid during a long push
- **GIVEN** a push sending keepalives whose rules at the tip are found invalid
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: access rules unavailable)` and exits with code 1

### Requirement: Keepalive does not extend a push
The keepalive MUST NOT add any wait, retry or deadline to a push, and the push permit SHALL be held until its result, as before. When the response is dropped (client gone, end of the shutdown drain), the processing MUST stop as when the request was dropped before this change. During a shutdown drain, keepalives SHALL continue until the push ends or the drain deadline cuts the stream.

#### Scenario: client gone
- **GIVEN** a push response that started with keepalives
- **WHEN** the client closes the connection
- **THEN** the processing stops, its git commands are killed and its push permit is released

#### Scenario: shutdown during a long push
- **GIVEN** a push sending keepalives when the gateway receives SIGTERM
- **WHEN** the push is still running at the end of `GITACL_DRAIN_SECS`
- **THEN** keepalives are sent until that deadline, then the stream is cut and `git push` fails
