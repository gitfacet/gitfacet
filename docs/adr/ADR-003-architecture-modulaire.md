# ADR-003 — Modular architecture: core and pluggable modules

**Status:** accepted, December 9, 2026. Implemented in pass 2 (code moves described in [`docs/architecture-modules.md`](../architecture-modules.md)); pass 1 only changes the documentation.

## Context

The gateway (`server/crates/gateway`) currently mixes four concerns in the same binary:

1. the choice of the served repository (`Config`, one instance = one repository);
2. identity (`identity.rs`, `enum Provider { Dev, Oidc }`);
3. access to the upstream (service token passed to josh);
4. reading the rules (`trait RulesSource`, implemented by `JoshSource`).

We need to be able to test the core without OIDC or GitHub (E2E suite in `dev`, [ADR-004](ADR-004-packaging-docker-railway.md)), to plug in several repositories or several organizations later, and to change identity provider without touching permissions.

## Decision

1. **A pure core.** `server/crates/acl` stays free of input/output: it reads the permission files it is given, computes roles and compiles the josh filter.
2. **Four pluggable interfaces**, defined in a new crate `server/crates/core`:
   - `TenantResolver`: which repository and which organization for this request;
   - `IdentityProvider`: who makes the request (`Person`, `Refused`, `Unavailable`);
   - `UpstreamBackend`: how to reach the upstream (GitHub, local repository);
   - `PolicyStore`: where to read the head and the rules (generalization of `RulesSource`).
3. **Rust style.** Same style as `RulesSource` today: methods that return `impl Future + Send`, wiring through generic types (`Gateway<T, I, U, P>`) or through an `enum` when several implementations coexist in the same binary; no dynamic objects (`dyn`).
4. **Module selection at startup**, through environment variables (`IDENTITY_PROVIDER`, etc.) and compile options (Cargo features) so as not to embed a useless module in the image.
5. **The core never sees a token**, neither the user's nor the upstream's: it receives an identity and an upstream access already prepared.

## Consequences

- The E2E suite wires `tenant-single` + `identity-dev` + `upstream-local-git` + `policy-josh`; Railway wires `tenant-single` + `identity-oidc` + `upstream-github` + `policy-josh`.
- The relay unit tests already use a fake `RulesSource`; they will move to a fake `PolicyStore` without an in-depth rewrite.
- File moves are done in pass 2, one module at a time, without behavior change, with the E2E suite as a safety net.

## Rejected alternatives

- **Dynamic objects (`Box<dyn …>`)**: not possible directly with `async` methods without an extra box, and useless as long as the choice is made at startup.
- **One binary per combination**: multiplies the images to publish and test.
- **Keep everything in `gateway`**: every new provider or new upstream would touch the relay.
