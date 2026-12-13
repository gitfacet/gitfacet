use super::*;

    /// A fast Git refusal keeps the whole HTTP 200 response and therefore keeps the request
    /// outcome derived from that status. An unknown write outcome still overrides it to `error`.
    #[tokio::test]
    #[cfg(feature = "telemetry")]
    async fn whole_git_refusal_keeps_http_request_outcome() {
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics);
        for status in [Ok(()), Err(NG_REASON), Err(UNKNOWN_REASON)] {
            let trace = telemetry
                .start(crate::telemetry::Operation::ReceivePack)
                .expect("test telemetry is enabled");
            let response = trace
                .run(async move {
                    Finished::Report {
                        messages: Vec::new(),
                        status,
                    }
                    .response(&main_outcome(true))
                })
                .await;
            axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
        }
        telemetry.flush();
        let outcome = |s: &opentelemetry_sdk::trace::SpanData| {
            s.attributes
                .iter()
                .find(|a| a.key.as_str() == "outcome")
                .map(|a| a.value.to_string())
        };
        let got: Vec<_> = spans
            .get_finished_spans()
            .unwrap()
            .iter()
            .filter(|s| s.name == "gateway.request")
            .map(outcome)
            .collect();
        assert_eq!(
            got,
            vec![Some("ok".into()), Some("ok".into()), Some("error".into())]
        );
    }
