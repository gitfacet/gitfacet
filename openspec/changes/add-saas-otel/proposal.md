## Why

OpenTelemetry is needed for the private GitFacet SaaS service, while the public OSS gateway and image should remain free of OTLP code and configuration surface. SaaS deployments also need a safe, secret-aware way to configure Grafana Cloud OTLP on Railway.

## What Changes

- Add an opt-in `telemetry` Cargo feature to `git-acl-gateway`, with a compile-time no-op implementation when disabled.
- Enable the feature for `gitfacet-saas` and keep telemetry tests in the feature-enabled CI lane.
- Build the public Docker image without the feature and omit the enabled telemetry source from the public export.
- Add optional Grafana Cloud endpoint and headers plus sampling and gzip settings to the SaaS Railway module, staging and production roots, and deployment workflows.
- Keep endpoint and headers empty-safe, with headers sensitive and never emitted in plans or logs.

## Impact

The private SaaS image retains the existing spans, metrics, privacy canary and OTLP/HTTP exporter. The public image has no exporter and ignores `OTEL_*` variables at compile time. Staging defaults to full sampling and production to 25 percent sampling.
