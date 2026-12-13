use super::*;

    // ---- Telemetry privacy canary.

    /// Captures every field of every `tracing` event emitted by the telemetry module.
    #[derive(Clone, Default)]
    #[cfg(feature = "telemetry")]
    struct TelemetryLogs(Arc<Mutex<String>>);

    #[cfg(feature = "telemetry")]
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for TelemetryLogs {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct V<'a>(&'a mut String);
            impl tracing::field::Visit for V<'_> {
                fn record_debug(&mut self, f: &tracing::field::Field, v: &dyn std::fmt::Debug) {
                    self.0.push_str(&format!("{}={v:?} ", f.name()));
                }
            }
            if event
                .metadata()
                .target()
                .starts_with("gitacl_gateway::telemetry")
            {
                event.record(&mut V(&mut self.0.lock().unwrap()));
            }
        }
    }

    /// Gateway with in-memory OpenTelemetry exporters, served over real HTTP.
    #[cfg(feature = "telemetry")]
    async fn traced_gateway(
        state_dir: &std::path::Path,
        max_connections: Option<usize>,
    ) -> (
        String,
        Arc<TestApp>,
        opentelemetry_sdk::trace::InMemorySpanExporter,
        opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) {
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics.clone());
        let mut cfg = test_cfg();
        cfg.state_dir = state_dir.to_path_buf();
        cfg.prepare_state_dir().unwrap();
        if let Some(max) = max_connections {
            cfg.limits.max_connections = max;
        }
        let (app, _, _) = gateway_cfg(false, Who::default(), cfg, telemetry).await;
        set_head(&app, HCANARY);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (base, app, spans, metrics)
    }

    #[cfg(feature = "telemetry")]
    fn private_state_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gitacl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Everything a test can see of exported telemetry, as text.
    #[cfg(feature = "telemetry")]
    fn exported(
        app: &TestApp,
        spans: &opentelemetry_sdk::trace::InMemorySpanExporter,
        metrics: &opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) -> (String, String) {
        app.gw.telemetry.flush();
        (
            format!("{:?}", spans.get_finished_spans().unwrap()),
            format!("{:?}", metrics.get_finished_metrics().unwrap()),
        )
    }

    /// `Authorization` value for `user`/`secret` (both with `MARK` replaced by the marker).
    /// Records every encoded form of the credential in `forms`: the exact header value and its
    /// base64 text, which do not contain the marker themselves.
    #[cfg(feature = "telemetry")]
    fn marked_credential(user: &str, secret: &str, forms: &mut Vec<String>) -> String {
        let (user, secret) = (user.replace("MARK", CANARY), secret.replace("MARK", CANARY));
        let header = basic_with(&user, &secret);
        let b64 = header["Basic ".len()..].to_string();
        forms.extend([header.clone(), b64]);
        header
    }

    /// Drives real requests whose path, query string, Basic credentials, identity fields
    /// (subject, issuer, e-mail, name), ref name, file names and response content all carry a
    /// marker, and checks that no exported span, metric, resource, or telemetry log field
    /// contains the marker or an encoded form of a credential.
    #[tokio::test]
    #[cfg(feature = "telemetry")]
    async fn telemetry_canary_never_leaves_the_process() {
        let logs = TelemetryLogs::default();
        let _log_guard =
            crate::telemetry::capture_logs(tracing_subscriber::layer::SubscriberExt::with(
                tracing_subscriber::Registry::default(),
                logs.clone(),
            ));
        let state = private_state_dir("canary");
        let (base, app, spans, metrics) = traced_gateway(&state, None).await;
        let http = reqwest::Client::new();
        let mark = |s: &str| s.replace("MARK", CANARY);
        let mut forms = Vec::new();
        let auth =
            |user: &str, forms: &mut Vec<String>| marked_credential(user, "MARK_token", forms);

        // Unknown repository whose path carries the marker.
        let r = http
            .get(format!(
                "{base}{}",
                mark("/MARK_org/MARK_repo.git/info/refs?service=git-upload-pack&MARK_q=1")
            ))
            .header("authorization", auth("claire", &mut forms))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        // Account absent from the directory, named after the marker.
        let r = http
            .get(format!(
                "{base}/private/depot.git/info/refs?service=git-upload-pack&{}=1",
                mark("MARK_q")
            ))
            .header("authorization", auth("MARK_user", &mut forms))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        // OIDC-like identities: subject, e-mail, issuer and name all carry the marker.
        for secret in [
            "oidc:MARK_sub:MARK@example.com",
            "oidc-iss:MARK.example:MARK_sub2:MARK_2@example.com",
        ] {
            let r = http
                .get(format!(
                    "{base}/private/depot.git/info/refs?service=git-upload-pack"
                ))
                .header(
                    "authorization",
                    marked_credential("MARK_person", secret, &mut forms),
                )
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 403);
        }
        // Advertisement of a view whose filter names the marked folder.
        let r = http
            .get(format!(
                "{base}/private/depot.git/info/refs?service=git-upload-pack&{}=1",
                mark("MARK_q")
            ))
            .header("authorization", auth("claire", &mut forms))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let adv = r.bytes().await.unwrap();
        let tip = String::from_utf8_lossy(
            &pktline::parse(&adv)
                .unwrap()
                .iter()
                .find_map(|p| match p {
                    pktline::Pkt::Data(d) if d.ends_with(b"refs/heads/main\n") => {
                        Some(d[..40].to_vec())
                    }
                    _ => None,
                })
                .unwrap(),
        )
        .into_owned();
        // Upload-pack: the (fake) josh echoes the filter, so the streamed body carries the marker.
        let mut b = Vec::new();
        push_data(&mut b, format!("want {tip} side-band-64k\n").as_bytes());
        push_flush(&mut b);
        push_data(&mut b, b"done\n");
        let r = http
            .post(format!(
                "{base}/private/depot.git/git-upload-pack?{}",
                mark("MARK_q")
            ))
            .header("authorization", auth("claire", &mut forms))
            .header("content-type", "application/x-git-upload-pack-request")
            .body(b)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let echoed = String::from_utf8_lossy(&r.bytes().await.unwrap()).into_owned();
        assert!(echoed.contains(CANARY), "{echoed}");
        // Push to a branch named after the marker, with a marked commit message in the pack.
        let mut b = Vec::new();
        push_data(
            &mut b,
            mark(&format!(
                "{H1} {H2} refs/heads/MARK_branch\0report-status side-band-64k\n"
            ))
            .as_bytes(),
        );
        push_flush(&mut b);
        b.extend_from_slice(mark("PACK MARK_commit_message").as_bytes());
        let r = http
            .post(format!("{base}/private/depot.git/git-receive-pack"))
            .header("authorization", auth("etienne", &mut forms))
            .header("content-type", "application/x-git-receive-pack-request")
            .body(b)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.bytes().await.unwrap();
        // Probes.
        for p in ["/ready", "/healthz"] {
            http.get(format!("{base}{p}")).send().await.unwrap();
        }
        // Let the server finish ending the streamed responses.
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The telemetry module logs nothing on the paths above: a setting carrying the marker is
        // refused, on this thread, with a telemetry log line, so the log check below is shown to
        // see that module's lines (same capture, same filter).
        let refused = crate::Telemetry::from_lookup(|name| {
            (name == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| mark("https://MARK.example/?MARK_q=1"))
        });
        assert!(!refused.is_enabled());

        let (spans_txt, metrics_txt) = exported(&app, &spans, &metrics);
        let logs_txt = logs.0.lock().unwrap().clone();
        assert!(
            logs_txt.contains("telemetry export disabled"),
            "the telemetry log capture saw no line: {logs_txt:?}"
        );
        // The test sees real telemetry: not a vacuous pass.
        for expected in [
            "gateway.request",
            "gateway.queue",
            "gateway.authenticate",
            "directory.person",
            "acl.filter",
            "josh.upload",
            "response.stream",
            "push.receive",
            "\"receive_pack\"",
            "\"private/depot\"",
            "\"completed\"",
        ] {
            assert!(spans_txt.contains(expected), "span output lacks {expected}");
        }
        assert!(metrics_txt.contains("gitfacet.gateway.requests"));
        // `/ready`, outside the concurrency limit, is still counted.
        assert!(
            metrics_txt.contains("\"probe\""),
            "/ready not counted: {metrics_txt}"
        );
        for (what, txt) in [
            ("spans", &spans_txt),
            ("metrics", &metrics_txt),
            ("telemetry logs", &logs_txt),
        ] {
            assert!(
                !txt.contains(CANARY),
                "{what} contain the canary marker: {txt}"
            );
            for form in &forms {
                assert!(
                    !txt.contains(form.as_str()),
                    "{what} contain an encoded credential ({form}): {txt}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    /// Waiting for a slot of the concurrency limit is measured (`gateway.queue`) and is part of
    /// the request's duration; what clients get is unchanged.
    #[tokio::test(flavor = "multi_thread")]
    #[cfg(feature = "telemetry")]
    async fn queue_wait_is_part_of_the_request() {
        let state = private_state_dir("queue");
        let (base, app, spans, _) = traced_gateway(&state, Some(1)).await;
        let http = reqwest::Client::new();
        let url = format!("{base}/private/depot.git/info/refs?service=git-upload-pack");
        // Holds the only slot for 400 ms (slow identity check).
        let first = tokio::spawn(
            http.get(&url)
                .header("authorization", basic_with("claire", "slow"))
                .send(),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = http
            .get(&url)
            .header("authorization", basic_with("claire", "x"))
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), 200);
        second.bytes().await.unwrap();
        let first = first.await.unwrap().unwrap();
        assert_eq!(first.status(), 200);
        first.bytes().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        app.gw.telemetry.flush();
        let finished = spans.get_finished_spans().unwrap();
        let took = |name: &str| -> Vec<Duration> {
            let mut d: Vec<Duration> = finished
                .iter()
                .filter(|s| s.name == name)
                .map(|s| s.end_time.duration_since(s.start_time).unwrap())
                .collect();
            d.sort();
            d
        };
        let queued = took("gateway.queue");
        assert_eq!(queued.len(), 2, "{queued:?}");
        // The second request waited for the first one's slot (about 300 ms).
        assert!(queued[0] < Duration::from_millis(100), "{queued:?}");
        assert!(queued[1] >= Duration::from_millis(200), "{queued:?}");
        // Both requests last at least that long: the wait is inside the request span.
        let requests = took("gateway.request");
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[0] >= Duration::from_millis(200), "{requests:?}");
        let _ = std::fs::remove_dir_all(&state);
    }

    /// #85: a push answered with keepalive packets is measured to its last byte. `push.receive`
    /// ends with the response and `push.run` is recorded from the processing task; an error
    /// reported in the Git status keeps the outcome of its HTTP status (`error`) on the phase
    /// and on the request, whose status class stays the real one (`2xx`).
    #[tokio::test(flavor = "multi_thread")]
    #[cfg(feature = "telemetry")]
    async fn streamed_push_telemetry_keeps_its_outcome() {
        let state = private_state_dir("keepalive-telemetry");
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics.clone());
        let mut cfg = test_cfg();
        cfg.state_dir = state.clone();
        cfg.push_keepalive_secs = 1;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) = gateway_cfg(false, Who::default(), cfg, telemetry).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let http = reqwest::Client::new();
        let send = |caps: &'static str| {
            let (parts, body) = failing_push(caps).into_parts();
            let http = http.clone();
            let base = base.clone();
            async move {
                let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
                let r = http
                    .post(format!("{base}{}", parts.uri))
                    .headers(parts.headers)
                    .body(body)
                    .send()
                    .await
                    .unwrap();
                let st = r.status();
                (st, r.bytes().await.unwrap())
            }
        };
        let (st, _) = send("report-status side-band-64k").await;
        assert_eq!(st, 502);
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(2200, Ordering::SeqCst);
        let (st, body) = send("report-status side-band-64k").await;
        assert_eq!(st, 200);
        assert!(body.starts_with(crate::push::KEEPALIVE));
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.gw.telemetry.flush();
        let finished = spans.get_finished_spans().unwrap();
        let attr = |s: &opentelemetry_sdk::trace::SpanData, k: &str| {
            s.attributes
                .iter()
                .find(|a| a.key.as_str() == k)
                .map(|a| a.value.to_string())
        };
        let pushes: Vec<_> = finished
            .iter()
            .filter(|s| {
                s.name == "gateway.request"
                    && attr(s, "operation").as_deref() == Some("receive_pack")
            })
            .collect();
        assert_eq!(pushes.len(), 2);
        let (fast, slow) = (pushes[0], pushes[1]);
        assert_eq!(attr(fast, "outcome").as_deref(), Some("error"));
        assert_eq!(attr(fast, "http.status_class").as_deref(), Some("5xx"));
        assert_eq!(attr(slow, "outcome").as_deref(), Some("error"));
        assert_eq!(attr(slow, "http.status_class").as_deref(), Some("2xx"));
        assert_eq!(attr(slow, "stream.end").as_deref(), Some("completed"));
        let phases =
            |name: &str, parent: &opentelemetry_sdk::trace::SpanData| -> Vec<(String, Duration)> {
                finished
                    .iter()
                    .filter(|s| s.name == name && s.parent_span_id == parent.span_context.span_id())
                    .map(|s| {
                        (
                            attr(s, "outcome").unwrap_or_default(),
                            s.end_time.duration_since(s.start_time).unwrap(),
                        )
                    })
                    .collect()
            };
        for (req, min) in [(fast, Duration::ZERO), (slow, Duration::from_millis(2200))] {
            let receive = phases("push.receive", req);
            assert_eq!(receive.len(), 1, "{receive:?}");
            assert_eq!(receive[0].0, "error");
            assert!(receive[0].1 >= min, "{receive:?}");
            let run = phases("push.run", req);
            assert_eq!(run.len(), 1, "{run:?}");
            assert_eq!(run[0].0, "error");
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    /// #85: a streamed push whose processing panics is counted as a failure, never as a
    /// success: `error` on `push.run`, on `push.receive` and on the request (status class
    /// `2xx`), and the client gets "push outcome unknown". Its log lines are checked by
    /// `push::tests::detached_task_panic_is_logged_and_releases_its_permit` (this runtime has
    /// several threads, so the per-thread log capture would not see them here).
    #[tokio::test(flavor = "multi_thread")]
    #[cfg(feature = "telemetry")]
    async fn streamed_push_panic_is_counted_as_an_error() {
        let state = private_state_dir("keepalive-panic");
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics.clone());
        let mut cfg = test_cfg();
        cfg.state_dir = state.clone();
        cfg.push_keepalive_secs = 1;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) = gateway_cfg(false, Who::default(), cfg, telemetry).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        let src = app.gw.policy.source();
        src.head_delay_ms.store(1200, Ordering::SeqCst);
        src.head_panic.store(true, Ordering::SeqCst);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let (parts, body) = failing_push("report-status side-band-64k").into_parts();
        let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        let r = reqwest::Client::new()
            .post(format!("{base}{}", parts.uri))
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body = r.bytes().await.unwrap();
        assert!(body.starts_with(crate::push::KEEPALIVE));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("push outcome unknown"), "{text}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.gw.telemetry.flush();
        let finished = spans.get_finished_spans().unwrap();
        let attr = |s: &opentelemetry_sdk::trace::SpanData, k: &str| {
            s.attributes
                .iter()
                .find(|a| a.key.as_str() == k)
                .map(|a| a.value.to_string())
        };
        let push = finished
            .iter()
            .find(|s| {
                s.name == "gateway.request"
                    && attr(s, "operation").as_deref() == Some("receive_pack")
            })
            .expect("push request span");
        assert_eq!(attr(push, "outcome").as_deref(), Some("error"));
        assert_eq!(attr(push, "http.status_class").as_deref(), Some("2xx"));
        for phase in ["push.receive", "push.run"] {
            let got: Vec<_> = finished
                .iter()
                .filter(|s| s.name == phase && s.parent_span_id == push.span_context.span_id())
                .map(|s| attr(s, "outcome").unwrap_or_default())
                .collect();
            assert_eq!(got, vec!["error".to_string()], "{phase}");
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    // ---- End-to-end example and overhead measurement (manual: `--ignored`, see
    // docs/observability.md). Both export real OTLP/HTTP protobuf to a receiver on 127.0.0.1.

    #[cfg(feature = "telemetry")]
    use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
    #[cfg(feature = "telemetry")]
    use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
    #[cfg(feature = "telemetry")]
    use opentelemetry_proto::tonic::common::v1::{any_value, KeyValue as PbKeyValue};

    #[derive(Default)]
    #[cfg(feature = "telemetry")]
    struct Received {
        traces: Vec<ExportTraceServiceRequest>,
        metrics: Vec<ExportMetricsServiceRequest>,
        authorized: usize,
        posts: usize,
        bytes: usize,
    }

    /// Minimal OTLP/HTTP receiver: decodes every export with the OTLP protobuf schema.
    #[cfg(feature = "telemetry")]
    async fn otlp_receiver() -> (String, Arc<Mutex<Received>>) {
        let got: Arc<Mutex<Received>> = Arc::default();
        let g = got.clone();
        let app = axum::Router::new().fallback(move |req: Request<Body>| {
            let got = g.clone();
            async move {
                let path = req.uri().path().to_string();
                let authorized = req.headers().get("authorization").is_some();
                let body = axum::body::to_bytes(req.into_body(), 64 << 20)
                    .await
                    .unwrap();
                let mut r = got.lock().unwrap();
                r.posts += 1;
                r.bytes += body.len();
                r.authorized += usize::from(authorized);
                match path.as_str() {
                    "/v1/traces" => r
                        .traces
                        .push(prost::Message::decode(body.as_ref()).expect("OTLP traces")),
                    "/v1/metrics" => r
                        .metrics
                        .push(prost::Message::decode(body.as_ref()).expect("OTLP metrics")),
                    _ => panic!("unexpected OTLP path"),
                }
                StatusCode::OK
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), got)
    }

    #[cfg(feature = "telemetry")]
    fn pb_attrs(attrs: &[PbKeyValue]) -> String {
        attrs
            .iter()
            .map(|kv| {
                let v = match kv.value.as_ref().and_then(|v| v.value.as_ref()) {
                    Some(any_value::Value::StringValue(s)) => s.clone(),
                    Some(any_value::Value::IntValue(i)) => i.to_string(),
                    Some(any_value::Value::BoolValue(b)) => b.to_string(),
                    Some(any_value::Value::DoubleValue(d)) => d.to_string(),
                    other => format!("{other:?}"),
                };
                format!("{}={v}", kv.key)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[cfg(feature = "telemetry")]
    async fn gateway_exporting_to(endpoint: &str) -> (String, Arc<TestApp>) {
        let telemetry = crate::telemetry::build_otlp(endpoint, 1.0).unwrap();
        let (app, _, _) = gateway_cfg(false, Who::default(), test_cfg(), telemetry).await;
        check(&app).await.unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (base, app)
    }

    /// `git ls-remote` against the gateway, exported over OTLP/HTTP to a local receiver; prints
    /// what the receiver decoded.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "manual: prints an example export"]
    #[cfg(feature = "telemetry")]
    async fn telemetry_example_ls_remote() {
        let (endpoint, got) = otlp_receiver().await;
        // SAFETY of the test: run alone (`--exact`); the exporter reads it at build time.
        std::env::set_var(
            "OTEL_EXPORTER_OTLP_HEADERS",
            "authorization=Basic%20dGVzdA==",
        );
        let (base, app) = gateway_exporting_to(&endpoint).await;
        std::env::remove_var("OTEL_EXPORTER_OTLP_HEADERS");
        let url = base.replace("http://", "http://claire:x@") + "/private/depot.git";
        let home = private_state_dir("lsremote-home");
        std::fs::create_dir_all(&home).unwrap();
        let out = tokio::process::Command::new("git")
            .args(["ls-remote", &url])
            .env("HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .await
            .unwrap();
        println!(
            "git ls-remote exit={} stdout:\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout)
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        app.gw.telemetry.shutdown().await;
        let r = got.lock().unwrap();
        println!(
            "receiver: {} POSTs, {} bytes, {} with an authorization header",
            r.posts, r.bytes, r.authorized
        );
        for req in &r.traces {
            for rs in &req.resource_spans {
                if let Some(res) = &rs.resource {
                    println!("resource: {}", pb_attrs(&res.attributes));
                }
                for ss in &rs.scope_spans {
                    for sp in &ss.spans {
                        let ms = (sp.end_time_unix_nano - sp.start_time_unix_nano) as f64 / 1e6;
                        println!(
                            "span {:<20} {:>8.3} ms parent={} {}",
                            sp.name,
                            ms,
                            !sp.parent_span_id.is_empty(),
                            pb_attrs(&sp.attributes)
                        );
                    }
                }
            }
        }
        #[cfg(feature = "telemetry")]
        use opentelemetry_proto::tonic::metrics::v1::metric::Data;
        for req in &r.metrics {
            for rm in &req.resource_metrics {
                for sm in &rm.scope_metrics {
                    for m in &sm.metrics {
                        match &m.data {
                            Some(Data::Sum(s)) => {
                                for p in &s.data_points {
                                    println!(
                                        "metric {} {} value={:?}",
                                        m.name,
                                        pb_attrs(&p.attributes),
                                        p.value
                                    );
                                }
                            }
                            Some(Data::Histogram(h)) => {
                                for p in &h.data_points {
                                    println!(
                                        "metric {} {} count={} sum={:?}",
                                        m.name,
                                        pb_attrs(&p.attributes),
                                        p.count,
                                        p.sum
                                    );
                                }
                            }
                            other => println!("metric {} {other:?}", m.name),
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&home);
        assert!(out.status.success());
        assert!(!r.traces.is_empty() && !r.metrics.is_empty());
    }

    /// Mean and percentiles of `n` sequential `info/refs` requests.
    #[cfg(feature = "telemetry")]
    async fn measure(base: &str, n: usize) -> (f64, f64, f64) {
        let http = reqwest::Client::new();
        let url = format!("{base}/private/depot.git/info/refs?service=git-upload-pack");
        let mut times = Vec::with_capacity(n);
        for _ in 0..n {
            let t = Instant::now();
            let r = http
                .get(&url)
                .header("authorization", basic("claire"))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200);
            r.bytes().await.unwrap();
            times.push(t.elapsed().as_secs_f64() * 1e6);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean = times.iter().sum::<f64>() / n as f64;
        (mean, times[n / 2], times[n * 99 / 100])
    }

    /// Overhead of telemetry: same request loop with export off, then on (to 127.0.0.1).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "manual: overhead measurement, run with --release"]
    #[cfg(feature = "telemetry")]
    async fn telemetry_overhead() {
        const N: usize = 5000;
        // Cost of the instrumentation calls when no request trace is installed.
        let t = Instant::now();
        for _ in 0..1_000_000 {
            crate::telemetry::timed(Phase::Filter, async {}, |_| PhaseOutcome::Ok).await;
            gitacl_core::observe::record(
                gitacl_core::observe::Probe::Rules(gitacl_core::observe::CacheUse::Hit),
                Instant::now(),
            );
        }
        println!(
            "disabled: one timed() + one observe::record() = {:.1} ns",
            t.elapsed().as_nanos() as f64 / 1e6
        );
        let (off, _, _) = gateway_with(false, Who::default(), None).await;
        check(&off).await.unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let off_base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(off.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let (endpoint, got) = otlp_receiver().await;
        let (on_base, on) = gateway_exporting_to(&endpoint).await;
        // Warm-up, then alternate rounds to spread machine noise over both.
        measure(&off_base, 500).await;
        measure(&on_base, 500).await;
        for round in 0..3 {
            let a = measure(&off_base, N).await;
            let b = measure(&on_base, N).await;
            println!(
                "round {round}: off mean {:.0} µs p50 {:.0} p99 {:.0} | on mean {:.0} µs p50 {:.0} p99 {:.0}",
                a.0, a.1, a.2, b.0, b.1, b.2
            );
        }
        on.gw.telemetry.shutdown().await;
        let r = got.lock().unwrap();
        let spans: usize = r
            .traces
            .iter()
            .flat_map(|t| &t.resource_spans)
            .flat_map(|rs| &rs.scope_spans)
            .map(|ss| ss.spans.len())
            .sum();
        println!(
            "receiver: {} POSTs, {} bytes, {spans} spans",
            r.posts, r.bytes
        );
    }
