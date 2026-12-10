## Context

Plan: `docs/design/saas-multitenant-blueprint.md` §2. This document only records the choices made during implementation and the deviations from the plan.

## Decisions

1. **Origin of the discovery.** The plan (§2.4) planned an origin derived from the request when `PUBLIC_URL` is missing. It remains `PUBLIC_URL` only (SEC-13: never the `Host` header). Without `PUBLIC_URL` while the provider publishes a discovery: `503`; provider without discovery (`dev`): `404`.
2. **Limits in the common configuration.** `GatewayConfig` carries a `limits` field (rate, connections, timeouts) in addition to the plan's fields: the SEC-05 limits stay adjustable by variable as before.
3. **Upstream refusal while reading the rules.** `RulesError` gains the `UpstreamDenied(code)` variant, never cached. It gives `502` to the client, the `ALERTE configuration amont` line in the log and a call to `tenants.upstream_denied`. A `401`/`403` from josh during a read relay follows the same path.
4. **`upstream-local-git`.** A token without a user is refused at startup (josh would not know how to use it); a user alone is allowed.
5. **Hardening checked on the first lease.** As long as the background check has not completed, the first lease performs it itself before any relay; a non-hardened josh gives `503`, then the process stops (code 2) as before.
6. **Anonymous listening.** Identification before repository resolution makes an anonymous client receive `401` (instead of `404`) on a repository that is not served. No scenario of the security suite depended on the old `404`.

## Risks / Trade-offs

- The josh mirror (`mirror`) is not repacked by the gateway: phase 0 verified no command for it. The endurance suite records its number of packs for information.
- In composed mode (josh in another container), no automatic maintenance: josh's `--gc` only, warning at startup.
