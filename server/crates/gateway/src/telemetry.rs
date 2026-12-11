//! Privacy-preserving request telemetry. Only typed operation, status and duration leave the process.
use std::{sync::Arc, time::Duration};

#[derive(Clone, Debug)]
pub struct Telemetry(Arc<Inner>);
#[derive(Debug)]
struct Inner {
    endpoint: Option<String>,
    sample: u32,
    client: reqwest::Client,
}

impl Telemetry {
    pub fn from_env() -> Self {
        let endpoint = std::env::var("GITACL_OTLP_ENDPOINT")
            .ok()
            .filter(|v| !v.is_empty());
        let sample = std::env::var("GITACL_TELEMETRY_SAMPLE_PERCENT")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|v: &u32| *v <= 100)
            .unwrap_or(100);
        Self(Arc::new(Inner {
            endpoint,
            sample,
            client: reqwest::Client::new(),
        }))
    }

    /// Emits a bounded, allowlisted event. Export is best-effort and never awaited by a request.
    pub fn record(&self, method: &axum::http::Method, status: u16, elapsed: Duration) {
        let operation = match *method {
            axum::http::Method::GET => "read",
            axum::http::Method::POST => "write",
            _ => "other",
        };
        let outcome = match status {
            200..=299 => "ok",
            400..=499 => "client_error",
            500..=599 => "server_error",
            _ => "other",
        };
        tracing::info!(
            telemetry = true,
            operation,
            outcome,
            status,
            duration_ms = elapsed.as_millis() as u64,
            "gateway request"
        );
        let Some(endpoint) = self.0.endpoint.clone() else {
            return;
        };
        if self.0.sample < 100 && (elapsed.as_nanos() as u32 % 100) >= self.0.sample {
            return;
        }
        let client = self.0.client.clone();
        tokio::spawn(async move {
            let body = event(operation, outcome, status, elapsed);
            let _ = client
                .post(endpoint)
                .json(&body)
                .timeout(Duration::from_millis(250))
                .send()
                .await;
        });
    }
    pub fn enabled(&self) -> bool {
        self.0.endpoint.is_some()
    }
}

fn event(operation: &str, outcome: &str, status: u16, elapsed: Duration) -> serde_json::Value {
    serde_json::json!({"resourceSpans":[],"resourceMetrics":[],"gitfacet":{"operation":operation,"outcome":outcome,"status":status,"duration_ms":elapsed.as_millis() as u64}})
}

impl Default for Telemetry {
    fn default() -> Self {
        Self::from_env()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_by_default_when_unset() {
        std::env::remove_var("GITACL_OTLP_ENDPOINT");
        assert!(!Telemetry::from_env().enabled());
    }
    #[test]
    fn event_allowlist_excludes_content_canaries() {
        let body = event("read", "ok", 200, Duration::from_millis(4)).to_string();
        for canary in [
            "CANARY_FILE_CONTENT",
            "CANARY_SECRET_PATH",
            "CANARY_COMMIT_MESSAGE",
            "CANARY_TOKEN",
        ] {
            assert!(!body.contains(canary));
        }
    }
}
