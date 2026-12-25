# ADR-032 — Facet-scoped signed webhooks and workspace security audit log

## Status

**Proposed, December 22, 2026.** Implemented by the change that adds this record. It builds on
[ADR-015](ADR-015-identities-and-service-accounts.md) (service accounts),
[ADR-024](ADR-024-main-governed-branches.md) (the default branch is the only policy authority),
[ADR-025](ADR-025-filtered-pull-requests.md) and
[ADR-026](ADR-026-ci-secrets-and-isolated-runners.md).

## Context

Teams want to react to repository activity from their own systems, and workspace admins want to know
who changed a security setting. Both features move information out of the filtered view:

- A webhook sends data to a server GitFacet does not control. An ordinary "send every push"
  webhook would publish the names of folders its owner cannot read.
- A webhook makes GitFacet's servers connect to an address chosen by a customer.
- An audit log is read by every workspace admin and kept for good, so one leaked secret in it
  stays leaked.

## Threat model

| Threat | Answer |
|---|---|
| **Server-side request forgery (SSRF)**: a URL pointing at an internal service, a cloud metadata address or loopback | HTTPS only, no user or password in the URL. The host name is resolved before connecting and **every** address returned must be public. IPv4 uses a blocklist of special ranges. IPv6 accepts only global unicast addresses, minus its special ranges, and refuses IPv4-mapped forms |
| **DNS rebinding**: a name that resolves to a public address for the check, then to a private one for the connection | The connection uses the address that was checked. No second resolution happens. The certificate is still verified against the host name |
| **Redirect to an internal address** | Redirects are never followed. A 3xx answer is a failed delivery |
| **Slow or huge answers** | One 5-second limit covers resolution, connection and response headers. The response body is not read or stored |
| **Hidden paths leaking through payloads** | Every event passes the read check below, for a declared service account and for the admin who saved the webhook. One unreadable path suppresses the whole event |
| **Leak through delivery history** | A suppressed event leaves no row, count or error. The settings API and page show status, HTTP code and duration, never the payload |
| **Leak through commit metadata** | The payload carries no commit message, author, commit identifier, pull request title or description. It says what to go and read, through GitFacet, with the reader's own rights |
| **Stolen signing secret** | Encrypted with AES-256-GCM before storage and bound to its webhook's ID, so a ciphertext copied to another row does not decrypt. Returned once, in the answer that creates the webhook |
| **Forged or replayed deliveries** | HMAC-SHA-256 over the timestamp and the exact body. Receivers reject old timestamps |
| **Secrets in the audit log** | Metadata is chosen field by field. A second filter drops any key that looks like a secret, at every depth, and caps the result at 8 KiB. Only the host of a webhook URL is recorded, because the rest of the URL often holds a credential |
| **Rewriting the audit log** | Database triggers reject `UPDATE`, `DELETE` and `TRUNCATE` |
| **Formulas run by a spreadsheet opening the CSV export** | Cells that start with `=`, `+`, `-`, `@`, `'`, a tab or a carriage return get a leading `'` |

## Decision

### 1. A webhook acts as a service account

`as_identity` is mandatory and names an `agent-…` account declared in the repository's directory.
A webhook covers one repository, or every repository of the workspace. Events are `push`,
`branch`, `pull_request`, `ci_run` and `permissions`. An unknown event name is refused.

An event is sent only if **both** of these identities can read **every** path it touched, under the
rules at the tip of the default branch when it is sent:

1. the service account in `as_identity`;
2. the person who last saved the webhook (`authorized_by`), who must still be a workspace admin.

The second condition is needed because a workspace admin is not a reader of every folder. Without
it, an admin could pick a service account with wider rights and learn the names of folders hidden
from them. Saving the webhook again replaces `authorized_by` with the person saving it.

The answer is also "do not send" when the rules cannot be read, when the change touched no path,
when the account is not declared, when a `.permissions` file above an affected path has an error,
and when a path missing from the default branch may have been hidden by a rule that moved with it.

A redelivery runs the whole check again with today's rules. If it is no longer allowed, the answer
is 404, the same as for a delivery that does not exist.

### 2. Delivery is a single attempt

Events are sent after the response to the request that caused them, so a slow receiver never delays
a push. There is no queue and no automatic retry: an admin can redeliver from the settings page.
A workspace can have 20 webhooks, and each keeps its latest 100 deliveries. The wire format is
described in [`webhooks.md`](../webhooks.md).

### 3. The signing secret is write-only

The encryption key is derived from `WEBHOOK_SECRET_KEY`, or from `BETTER_AUTH_SECRET` when that
variable is not set. Changing the one in use makes the stored secrets unreadable: deliveries then
fail until the webhooks are recreated. To change one webhook's secret, delete it and create it again.

### 4. The audit log is append-only and best effort

`workspace_audit_events` records who did what, on which resource and when:

| Area | Actions |
|---|---|
| Team | invitation created or revoked; member joined, role changed, removed or left |
| CI | runner organization connected or removed; runner pool created, updated or disabled, its encryption key changed, a registration token issued; runner registered or revoked |
| Pull requests | merge protections changed or reset |
| Repositories | created, opened or closed with `gfct` |
| Webhooks | created, updated, deleted, tested, redelivered |

- Team changes are recorded by a Better Auth plugin rather than by the settings routes. Better Auth
  exposes the same operations under `/api/auth/organization/*`, and a call made there directly must
  not escape the log.
- People appear by ID. No email address is stored, since a line can never be erased.
- An IP address is stored only as an HMAC-SHA-256 keyed with a server secret. A plain SHA-256 of
  an IPv4 address can be reversed by hashing all of them.
- A failed write is reported in the server log and does not undo the change it describes. The log is
  therefore strong evidence of what it contains, not proof that nothing else happened.
- The table has no foreign key to the workspace: the log outlives a deleted workspace.

Only workspace admins can read it, on screen or as JSON or CSV. Answers use `no-store`.

## Consequences

- A webhook can stay silent on purpose. The settings page states the rule, and never says that a
  given event was suppressed: that would reveal that something hidden changed.
- A commit that mixes a readable folder and a hidden one produces no event. Splitting the event
  would reveal nothing by itself, but receivers would treat a partial list as the full change.
- Pushes made directly on GitHub, changes of more than 4,096 paths, pull request closures and CI
  jobs that time out or fail to start produce no event today.
- The audit table grows without limit. Any retention policy needs a migration that changes the
  triggers, which makes it a visible decision.
- A database owner can still disable the triggers. They protect against application bugs and
  injected queries, not against someone who controls the database.

## Rejected alternatives

- **Remove hidden paths and send the rest.** The receiver could not tell a partial event from a
  complete one, and the timing would still reveal activity.
- **Check only `as_identity`.** See decision 1: it turns webhook administration into a way to read
  hidden names.
- **Validate the URL only when it is saved.** The name can point elsewhere by the time of delivery.
- **Return the secret to admins on request.** Every admin account would then be a way to forge
  events.
- **Fail the change when its audit line cannot be written.** A database incident would block
  removing a compromised member.
