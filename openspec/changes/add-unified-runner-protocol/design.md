# Design

The decisions and the rejected alternatives are in
[ADR-030](../../../docs/adr/ADR-030-unified-runner-protocol.md). This file maps them to the code.

| Part | Code |
|---|---|
| Workflow fields and digest | `server/crates/acl/src/workflow.rs`, `web/lib/ci-workflow.ts`, vectors in `server/crates/acl/testdata/workflow-v2.json` |
| Protocol validation and signatures | `web/lib/ci-runner-pools.ts`, `web/lib/server/runner-auth.ts` |
| Pools, leases, routing, sealed secrets | `web/lib/server/ci-runner-pools.ts` |
| Claim | Shared guards in `web/lib/ci-claim-service.ts` (`claimVerifiedRun`), pool side in `web/lib/server/ci-pool-claim.ts` |
| Admin API | `web/lib/ci-runner-pool-settings.ts`, routes under `/api/org/workspace/runner-pools` |
| Job identity | `web/lib/ci-job-oidc.ts`, routes under `/api/oidc/ci/.well-known` |
| Fly sizes and job environment | `web/lib/fly-ci-runners.ts`, `ci-runner/entrypoint.sh` |

## States of a pool run

`queued` → `running` → `completed`. A lease does not change the status: it sets `runner_id`,
`lease_id` and `lease_expires_at` on a `queued` run, and another runner may take the run once the
lease expires. A run that no runner can execute is inserted as `skipped`.

## Follow-up

`ci-pool-claim.ts` reads `main` with its own copy of the loader used by the managed claim route,
because another open change rewrites that route. The two should be merged once it lands.
