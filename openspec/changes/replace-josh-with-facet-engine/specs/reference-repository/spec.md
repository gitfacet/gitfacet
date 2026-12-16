# Delta: reference-repository

## Purpose

Replace the local reference plus loopback Josh service with native `MainRepository` and
`FacetRepository` storage.

### Requirement: Native repositories

The gateway SHALL synchronize `/cache/<tenant>/<repo>/main.git` from GitHub and materialize
`facets.git` with one-way alternates, validated metadata and atomic refs. Webhooks are hints only.
Fresh remote head checks, branch validation, outage behavior, isolation and envelope guarantees stay
unchanged. No runtime process, filtered URL or `JOSH_*` setting is used.

#### Scenario: rebuild after loss
- **GIVEN** `facets.git` is missing
- **WHEN** a read arrives
- **THEN** the gate returns bounded retry while rebuilding from `main.git`, then serves a validated
  namespace
