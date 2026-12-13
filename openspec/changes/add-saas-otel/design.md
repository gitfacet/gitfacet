## Decisions

1. The existing telemetry implementation is compiled as a feature-gated module. The disabled module preserves the gateway instrumentation API with no-op methods, so request handling stays identical and no OTLP crate is linked into the OSS binary.
2. Production OpenTelemetry crates are optional dependencies activated only by `telemetry`. The protobuf schema, SDK testing support, and `prost` remain dev-dependencies for feature-gated tests. The SaaS gateway dependency enables the production feature directly. The public Docker build uses no telemetry feature or OTLP dependencies.
3. The public assembly removes the enabled telemetry source and feature-gated test files, strips the OTLP and telemetry-test dependencies, and keeps only the no-op module for clean default builds.
4. Railway receives endpoint and sampling/compression values as non-secret variables. Headers are passed as a sensitive map entry only when non-empty. GitHub Actions forwards the endpoint from environment variables and headers from environment secrets through `TF_VAR_*`.
5. Root defaults keep `oss-demo` and unset Grafana settings fail-safe. Staging samples at `1`, production at `0.25`, and both use gzip.

## Risks / Trade-offs

- Telemetry unit and integration tests are feature-gated and therefore run in a separate CI command. The default lane still compiles and tests the no-op path.
- The public source export retains the feature declaration for Cargo check configuration, but omits the enabled implementation and optional dependencies are unused in the default build.
