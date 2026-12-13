## 1. Cargo and image boundary

- [x] 1.1 Gate gateway OpenTelemetry dependencies and implementation behind `telemetry`.
- [x] 1.2 Add disabled compile-time no-ops and keep gateway behavior unchanged.
- [x] 1.3 Enable telemetry for `gitfacet-saas` and build the public Docker image explicitly without it.
- [x] 1.4 Remove enabled telemetry source from `assemble-public.sh` output.

## 2. CI and documentation

- [x] 2.1 Run default and `--features telemetry` clippy and tests in `server-rust`.
- [x] 2.2 Document the SaaS-only boundary and Railway variables.
- [x] 2.3 Record the change in OpenSpec.

## 3. Railway and CD

- [x] 3.1 Add optional endpoint, sensitive headers, sampler and compression variables to the Railway module and SaaS roots.
- [x] 3.2 Forward GitHub environment variables and secrets in SaaS CD and infra plan workflows.
- [x] 3.3 Verify OpenTofu dry run and workflow static checks.
