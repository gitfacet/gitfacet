# Proposal

## Why

The public demo gateway has a valid origin, but a browser request to `/` currently receives the
generic Git route error. That makes the deployment look broken even though repository paths and
the health endpoints are available. The landing response must remain repository-neutral and must
not invoke authentication, tenant resolution, Josh, or the upstream repository.

The landing route also needs to be observable as a successful probe. `HEAD /` is a common
availability check and must have the same public status as `GET /` while obeying normal HTTP HEAD
body handling.

## What changes

- Serve a constant landing response for unauthenticated `GET /` and `HEAD /`.
- Classify both methods at `/` as the telemetry `probe` operation.
- Exercise the route and telemetry classification in gateway tests and validate both methods in the
  deployed smoke check.
- Keep manual Railway redeploys and existing SaaS smoke callers compatible with older images. The
  chained `workflow_run` path enables the landing assertion because it deploys the freshly tested
  release, while `workflow_dispatch` explicitly allows the legacy 404 until `dist/release` is
  regenerated.
- Record the landing capability in the checksummed distributable manifest so the deploy gate uses
  release metadata instead of a second source-code guess.
- Document the public route and its security boundary in the image specification, server README,
  observability guide, and security exposure table.

## Scope and compatibility

The route only handles the exact root path. Git requests without an explicit repository path still
follow the normal Git route and authentication checks. No repository, tenant, identity, upstream,
or credential information is added to the landing response or its telemetry attributes.
