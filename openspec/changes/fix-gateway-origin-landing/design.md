# Design

## Request handling

The gateway checks the exact path `/` before Git path parsing. `GET` and `HEAD` return the same
constant, repository-neutral response without authentication or module calls. All other paths,
including Git requests with no repository component, keep the existing route and authentication
behavior. Telemetry classifies the two landing methods as `probe`.

The handler returns the same representation for `GET` and `HEAD` and declares its representation
length explicitly. Hyper suppresses the body for `HEAD` during HTTP framing while retaining the
`GET` representation's `Content-Length`. The handler test covers the shared response, and a real
HTTP test covers the wire-level headers and empty HEAD body. The deployed smoke check also verifies
the wire-level status with `curl -I`.

## Deployment compatibility

`cd-railway` receives either a newly generated `dist-release` artifact through `workflow_run` or
the snapshot already on `main` through `workflow_dispatch`. `dist/assemble.sh` records the
capability in the checksummed `DIST_MANIFEST.txt`, and the build step exports `landing_route` from
that manifest. A chained artifact without the route fails explicitly, so it cannot silently skip the
assertion. Manual redeploys emit an explicit notice and keep `landing_route=false` for an older
snapshot. The smoke script takes that output as `SMOKE_EXPECT_LANDING`, disabled by default for
existing callers, while readiness, discovery, authentication and TLS remain checked.

## Documentation

The canonical image-deployable requirement is updated together with this proposal. The server
README, observability table, security exposure table, and smoke script describe the same exact-path
behavior. No promise is made about a bare-origin Git clone, which still requires a repository path.
