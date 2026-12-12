# Tasks

## Implementation

- [x] Add a public `GET /` and `HEAD /` landing response before Git path parsing.
- [x] Classify `GET /` and `HEAD /` as telemetry probes and add unit coverage.
- [x] Verify the wire-level `Content-Length` and empty response body for `HEAD /`.
- [x] Extend the deployed smoke check to validate the landing response and `HEAD /` on fresh
  chained releases.
- [x] Skip only the landing assertion for manual redeploys of an older `dist/release` snapshot.
- [x] Record and verify the landing capability in `DIST_MANIFEST.txt` before enabling the chained
  smoke assertion.
- [x] Update the image specification, server README, and observability documentation.
- [x] Remove wording that suggests a bare-origin Git clone receives the landing response.
