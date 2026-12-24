//! Library-level checks of one job: timeout, refused claims, signing vector.
mod common;
use base64::{engine::general_purpose::STANDARD, Engine};
use common::*;
use ed25519_dalek::{Signer, SigningKey};
use gfct_runner::executor::Executor;
use gfct_runner::job::{self, JobOptions};
use gfct_runner::protocol::{signing_payload, Claim, Conclusion};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// Runs one claim with the shell executor. The runner's decryption key is `[7; 32]`.
fn run(mock: &Mock, claim: serde_json::Value, minute: Duration) -> (Conclusion, String) {
    let claim: Claim = serde_json::from_value(claim).unwrap();
    let options = JobOptions {
        executor: Executor::SandboxShell,
        rootless_docker: false,
        default_image: "unused".into(),
        work_dir: mock.jobs_dir(),
        allow_insecure_http: false,
        minute,
    };
    let key = crypto_box::SecretKey::from([7u8; 32]);
    let result = job::run(JOB_ID, &claim, &key, &options, &AtomicBool::new(false));
    mock.assert_no_job_left_behind();
    result
}

#[test]
fn job_over_its_time_is_stopped_even_when_it_ignores_sigterm() {
    let mock = Mock::start();
    let script = "trap '' TERM\necho started\nwhile :; do sleep 1; done";
    let start = Instant::now();
    let (conclusion, logs) = run(&mock, claim(&mock.url, script), Duration::from_millis(500));
    assert_eq!(conclusion, Conclusion::TimedOut);
    assert!(logs.starts_with("started\n"), "{logs}");
    assert!(logs.ends_with("gfct-runner: the job timed out\n"), "{logs}");
    assert!(start.elapsed() < Duration::from_secs(30));
}

#[test]
fn unusable_claims_are_reported_as_failures_without_running() {
    let own = crypto_box::SecretKey::from([7u8; 32]).public_key();
    let other = crypto_box::SecretKey::from([8u8; 32]).public_key();
    let secret = |key, name: &str| json!({ "allowlist_json": ["KEY"], "sealed_secrets": { name: seal_for(key, "v") } });
    let mock = Mock::start();
    for (overrides, message) in [
        (secret(&own, "OTHER"), "not in the job allowlist"),
        (secret(&other, "KEY"), "not encrypted for this runner's key"),
        (
            json!({ "allowlist_json": ["PATH"] }),
            "reserved variable name",
        ),
        (
            json!({ "env": { "GITFACET_ID_TOKEN": "forged" } }),
            "reserved variable name",
        ),
        (
            json!({ "env": { "LD_PRELOAD": "/tmp/x.so" } }),
            "reserved variable name",
        ),
        (json!({ "timeout_minutes": 0 }), "timeout_minutes"),
        (json!({ "timeout_minutes": 61 }), "timeout_minutes"),
        (
            json!({ "image": "--privileged" }),
            "invalid container image",
        ),
        (
            json!({ "clone_url": "http://gateway.example/r.git" }),
            "non-HTTPS",
        ),
        (json!({ "token": "wrong" }), "could not fetch the source"),
    ] {
        let mut claim = claim(&mock.url, "echo SHOULD_NOT_RUN");
        merge(&mut claim, overrides.clone());
        let (conclusion, logs) = run(&mock, claim, Duration::from_secs(60));
        assert_eq!(conclusion, Conclusion::Failure, "{overrides}");
        assert!(logs.contains(message), "{overrides}: {logs}");
        assert!(!logs.contains("SHOULD_NOT_RUN"));
    }
    // The same helper, unmodified, does run a valid claim.
    let mut valid = claim(&mock.url, "echo \"${#KEY}\"");
    merge(&mut valid, secret(&own, "KEY"));
    assert_eq!(
        run(&mock, valid, Duration::from_secs(60)),
        (Conclusion::Success, "1\n".into())
    );
}

/// Vector published in docs/self-hosted-runners.md, computed with another implementation (Node.js).
#[test]
fn signature_matches_the_documented_vector() {
    let key = SigningKey::from_bytes(&std::array::from_fn(|i| i as u8));
    let nonce = "000102030405060708090a0b0c0d0e0f";
    let payload = signing_payload("POST", "/api/v1/runner/poll", 1_766_440_000, nonce, b"{}");
    let vector = [
        STANDARD.encode(key.verifying_key().as_bytes()),
        STANDARD.encode(key.sign(payload.as_bytes()).to_bytes()),
    ];
    let expected = [
        "A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg=",
        "n8OHXWibeLXN8mJ7WPIBwGURHOo+RGH6nNDZ+FWaw7YI1cs9U1eM952bncqi9uW19v12OEbMvPPhAcaV60zmCQ==",
    ];
    assert_eq!(vector, expected);
    let docs = include_str!("../../docs/self-hosted-runners.md");
    assert!(expected.iter().all(|value| docs.contains(value)));
}
