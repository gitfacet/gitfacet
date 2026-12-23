mod common;
use base64::{engine::general_purpose::STANDARD, Engine};
use common::*;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;

#[test]
fn register_sends_public_keys_and_stores_a_private_identity() {
    let mock = Mock::start();
    let output = mock
        .runner(&["register", "--url", &mock.url, "--name", "builder-1"])
        .args(["--ephemeral", "--labels", "gpu,eu"])
        .env("GFCT_RUNNER_TOKEN", REGISTRATION_TOKEN)
        .output()
        .unwrap();
    assert_ok(&output);

    let state = mock.state.lock().unwrap();
    let sent = &state.registrations[0];
    assert_eq!(sent["name"], "builder-1");
    assert_eq!(sent["ephemeral"], true);
    assert_eq!(sent["labels"], serde_json::json!(["gpu", "eu"]));

    let mode = std::fs::metadata(mock.config())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let text = std::fs::read_to_string(mock.config()).unwrap();
    let config: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(config["runner_id"], RUNNER_ID);
    assert_eq!(config["poll_interval_ms"], 100);
    assert_eq!(config["ephemeral"], true);

    // The stored private keys match the public keys that were sent.
    let key = |name: &str| -> [u8; 32] {
        let encoded = config[name].as_str().unwrap();
        STANDARD.decode(encoded).unwrap().try_into().unwrap()
    };
    let signing = ed25519_dalek::SigningKey::from_bytes(&key("signing_private_key_b64"));
    let encryption = crypto_box::SecretKey::from(key("encryption_private_key_b64"));
    assert_eq!(
        sent["signing_public_key_b64"],
        STANDARD.encode(signing.verifying_key().as_bytes())
    );
    assert_eq!(
        sent["encryption_public_key_b64"],
        STANDARD.encode(encryption.public_key().as_bytes())
    );

    let printed = [output.stdout, output.stderr].concat();
    let printed = String::from_utf8(printed).unwrap();
    for secret in [
        REGISTRATION_TOKEN,
        config["signing_private_key_b64"].as_str().unwrap(),
        config["encryption_private_key_b64"].as_str().unwrap(),
    ] {
        assert!(!printed.contains(secret));
    }
    assert!(!text.contains(REGISTRATION_TOKEN));
}

#[test]
fn register_refuses_plain_http_to_a_remote_host() {
    let mock = Mock::start();
    let output = mock
        .runner(&[
            "register",
            "--url",
            "http://gitfacet.example",
            "--name",
            "x",
        ])
        .args(["--token", REGISTRATION_TOKEN])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("non-HTTPS"), "{stderr}");
    assert!(!mock.config().exists());
}

#[test]
fn refused_registration_leaves_no_file() {
    let mock = Mock::start();
    let output = mock
        .runner(&[
            "register",
            "--url",
            &mock.url,
            "--name",
            "x",
            "--token",
            "wrong-token",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("registration_refused"), "{stderr}");
    assert!(!stderr.contains("wrong-token"));
    let parent = mock.config().parent().unwrap().to_owned();
    assert_eq!(std::fs::read_dir(parent).unwrap().count(), 0);
}

#[test]
fn run_refuses_an_identity_readable_by_other_users() {
    let mock = Mock::start();
    mock.register(&["--ephemeral"]);
    std::fs::set_permissions(mock.config(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let output = mock
        .runner(&["run", "--executor", "sandbox-shell"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("chmod 600"));
    assert!(mock.state.lock().unwrap().polls.is_empty());
}
