# Design

## Request handling

The gateway checks the exact path `/` before Git path parsing. `GET` and `HEAD` return the same
constant, repository-neutral response without authentication or module calls. All other paths,
including Git requests with no repository component, keep the existing route and authentication
behavior. Telemetry classifies the two landing methods as `probe`.

The handler explicitly removes the body for `HEAD` while preserving the landing status and headers.
The handler test verifies that suppression, while the deployed smoke check verifies the wire-level
status with `curl -I`.

## Deployment compatibility

`cd-railway` receives either a newly generated `dist-release` artifact through `workflow_run` or
the snapshot already on `main` through `workflow_dispatch`. The build step verifies the artifact
contents and exports `landing_route=true` only when the gateway source contains the landing
implementation. The smoke script takes that output as `SMOKE_EXPECT_LANDING`, disabled by default
for existing callers. A stale chained artifact and a manual redeploy therefore still validate
readiness, discovery, authentication and TLS without claiming that an older image contains the
landing route.

## Documentation

The canonical image-deployable requirement is updated together with this proposal. The server
README, observability table, security exposure table, and smoke script describe the same exact-path
behavior. No promise is made about a bare-origin Git clone, which still requires a repository path.
