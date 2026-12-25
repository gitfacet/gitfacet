# Outbound webhooks

A webhook sends a signed HTTPS request to your server when something changes in a repository.
Workspace admins manage them in **Settings → Webhooks**, or from a terminal with
[`gfct webhook`](../cli/README.md#webhooks-audit-log-and-service-account-secrets). The reasons behind
these rules are in [ADR-032](adr/ADR-032-scoped-webhooks-and-audit-log.md).

## What you receive, and what you do not

Each webhook acts as a service account (`agent-…`). An event is sent only if that account **and**
the admin who last saved the webhook can read every path the event touched. Otherwise nothing is
sent and nothing appears in the history. If you expected an event and it did not arrive, check
both sets of rights.

These also produce no event: pushes made directly on GitHub, changes of more than 4,096 paths, pull
requests being closed, and CI jobs that time out or fail to start. A merged pull request arrives as
a `push`.

## Request

```http
POST /your/path HTTP/1.1
Content-Type: application/json
User-Agent: GitFacet-Webhook/1
X-GitFacet-Event: push
X-GitFacet-Delivery: 7f3c0c1e-5a0b-4a55-9b0e-0f6f2f8f7f11
X-GitFacet-Timestamp: 1798000000
X-GitFacet-Signature-256: sha256=<64 hexadecimal digits>
```

```json
{
  "event": "push",
  "created_at": "2026-12-22T10:00:00.000Z",
  "workspace": { "id": "…" },
  "repository": { "id": "…", "name": "…" },
  "data": { "branch": "main", "paths": ["docs/guide.md"] }
}
```

| Event | Sent when | `data` |
|---|---|---|
| `push` | The default branch changed | `branch`, `paths` |
| `permissions` | A push to the default branch changed `.permissions` files. Sent in addition to `push` | `branch`, `paths` (the `.permissions` files only) |
| `branch` | Another branch changed | `branch`, `paths` |
| `pull_request` | A pull request was opened or approved | `action` (`opened` or `approved`), `number`, `branch`, `paths` |
| `ci_run` | A CI job reported its result | `job_id`, `job_name`, `conclusion`, `branch`, `folders` (`""` is the repository root) |
| `ping` | An admin sent a test | none, and no `repository` |

Payloads contain no commit message, author or commit identifier. Read the details through GitFacet
with an identity that has the rights.

Answer with a 2xx status within 5 seconds. Redirects are not followed and there is no automatic
retry. An admin can redeliver from the settings page. A redelivery keeps its
`X-GitFacet-Delivery` ID, so you can ignore one you already handled. It is signed again with a new
timestamp and may order the JSON keys differently.

## Verify the signature

The signature is the HMAC-SHA-256 of `<timestamp>.<raw body>`, keyed with the secret shown once when
the webhook was created (the whole string, `whsec_` included). Use the raw bytes you received, not
JSON you parsed and serialized again.

```js
import { createHmac, timingSafeEqual } from "node:crypto";

function verify(secret, headers, rawBody) {
  const timestamp = Number(headers["x-gitfacet-timestamp"]);
  if (!Number.isInteger(timestamp) || Math.abs(Date.now() / 1000 - timestamp) > 300) return false;
  const expected = Buffer.from(`sha256=${createHmac("sha256", secret).update(`${timestamp}.${rawBody}`).digest("hex")}`);
  const actual = Buffer.from(headers["x-gitfacet-signature-256"] ?? "");
  return expected.length === actual.length && timingSafeEqual(expected, actual);
}
```

Lost the secret, or need a new one? Delete the webhook and create it again.
