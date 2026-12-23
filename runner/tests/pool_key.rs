//! One encryption key shared by every runner of a pool.
mod common;
use base64::{engine::general_purpose::STANDARD, Engine};
use common::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn keygen(out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gfct-runner"))
        .args(["keygen-encryption", "--out"])
        .arg(out)
        .output()
        .unwrap()
}

/// Checks that the output is one public key and nothing else.
fn public_key(output: &Output) -> crypto_box::PublicKey {
    assert_ok(output);
    assert!(output.stderr.is_empty());
    let text = std::str::from_utf8(&output.stdout).unwrap();
    let key = STANDARD.decode(text.strip_suffix('\n').unwrap()).unwrap();
    crypto_box::PublicKey::from(<[u8; 32]>::try_from(key).unwrap())
}

#[test]
fn keygen_writes_a_private_file_and_prints_only_the_public_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys/pool.key");
    let output = keygen(&path);
    let public = public_key(&output);

    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let stored = std::fs::read_to_string(&path).unwrap();
    let private: [u8; 32] = STANDARD.decode(stored.trim()).unwrap().try_into().unwrap();
    assert_eq!(crypto_box::SecretKey::from(private).public_key(), public);
    assert_ne!(output.stdout, stored.as_bytes());

    // A second run must not destroy the key that the pool uses.
    let again = keygen(&path);
    assert!(!again.status.success());
    assert!(again.stdout.is_empty());
    assert!(String::from_utf8_lossy(&again.stderr).contains("already exists"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), stored);
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn two_runners_with_the_pool_key_both_decrypt_the_same_secret() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pool.key");
    let public = public_key(&keygen(&path));
    // Sealed once, before any runner exists.
    let sealed = seal_for(&public, "shared-pool-secret");

    let mut signing_keys = Vec::new();
    for lifetime in [&["--ephemeral"][..], &[]] {
        let mock = Mock::start();
        let file = path.to_str().unwrap();
        mock.register(&[&["--encryption-key-file", file], lifetime].concat());
        {
            let state = mock.state.lock().unwrap();
            let sent = &state.registrations[0];
            assert_eq!(
                sent["encryption_public_key_b64"],
                STANDARD.encode(public.as_bytes())
            );
            signing_keys.push(sent["signing_public_key_b64"].clone());
        }
        // sandbox-shell needs a single-use identity. This turns the lasting runner into one without
        // touching its keys.
        let mut identity: serde_json::Value =
            serde_json::from_slice(&std::fs::read(mock.config()).unwrap()).unwrap();
        identity["ephemeral"] = json!(true);
        std::fs::write(mock.config(), identity.to_string()).unwrap();

        mock.offer(
            r#"[[ "$KEY" == shared-pool-secret ]] && echo "decrypted ${#KEY}""#,
            json!({ "allowlist_json": ["KEY"], "sealed_secrets": { "KEY": sealed.clone() } }),
        );
        let output = mock
            .runner(&["run", "--executor", "sandbox-shell"])
            .output()
            .unwrap();
        assert_ok(&output);
        assert_eq!(mock.callback(), ("success".into(), "decrypted 18\n".into()));
    }
    // Sharing the encryption key does not share the identity.
    assert_ne!(signing_keys[0], signing_keys[1]);
}

#[test]
fn the_pool_key_never_reaches_the_job_or_the_logs() {
    let mock = Mock::start();
    let path = mock.dir.path().join("pool.key");
    let public = public_key(&keygen(&path));
    let private = std::fs::read_to_string(&path).unwrap().trim().to_owned();
    let registered = mock
        .runner(&["register", "--url", &mock.url, "--name", "x", "--ephemeral"])
        .args(["--token", REGISTRATION_TOKEN, "--encryption-key-file"])
        .arg(&path)
        .output()
        .unwrap();
    assert_ok(&registered);
    let identity: serde_json::Value =
        serde_json::from_slice(&std::fs::read(mock.config()).unwrap()).unwrap();
    assert_eq!(identity["encryption_private_key_b64"], private);
    // As the documentation requires with sandbox-shell: the job has the runner's user id.
    std::fs::remove_file(&path).unwrap();

    // The log filter does not know the runner's keys, so a leaked key would show up here.
    mock.offer(
        r#"env
find .. -type f -not -path '*/.git/objects/*' -exec cat {} +
echo "dumped ${#KEY}""#,
        json!({ "allowlist_json": ["KEY"], "sealed_secrets": { "KEY": seal_for(&public, "value") } }),
    );
    let ran = mock
        .runner(&["run", "--executor", "sandbox-shell"])
        .output()
        .unwrap();
    assert_ok(&ran);
    let (conclusion, logs) = mock.callback();
    assert_eq!(conclusion, "success", "{logs}");
    // The dump did cover the environment and the files of the job.
    for expected in ["KEY=[REDACTED]", "hello from the repo", "dumped 5"] {
        assert!(logs.contains(expected), "{expected}: {logs}");
    }

    let signing = identity["signing_private_key_b64"].as_str().unwrap();
    let hex = |key: &str| -> String {
        let bytes = STANDARD.decode(key).unwrap();
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    };
    let printed = [registered.stdout, registered.stderr, ran.stdout, ran.stderr].concat();
    let printed = String::from_utf8(printed).unwrap();
    for key in [private.clone(), hex(&private), signing.into(), hex(signing)] {
        assert!(!logs.contains(&key), "a private key reached the job");
        assert!(!printed.contains(&key), "a private key was printed");
    }
}

#[test]
fn without_a_key_file_each_runner_makes_its_own_encryption_key() {
    let mock = Mock::start();
    mock.register(&[]);
    mock.register(&["--ephemeral"]);
    let state = mock.state.lock().unwrap();
    let key = |runner: usize| &state.registrations[runner]["encryption_public_key_b64"];
    assert!(key(0).is_string());
    assert_ne!(key(0), key(1));
}

#[test]
fn an_unsafe_or_invalid_key_file_is_refused_before_registration() {
    let mock = Mock::start();
    let path = mock.dir.path().join("pool.key");
    public_key(&keygen(&path));
    let private = std::fs::read_to_string(&path).unwrap();
    let set_mode = |mode: u32| {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let refused = |case: &str, message: &str| {
        let output = mock
            .runner(&["register", "--url", &mock.url, "--name", "x"])
            .args(["--token", REGISTRATION_TOKEN, "--encryption-key-file"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{case}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{case}: {stderr}");
        assert!(!stderr.contains(private.trim()));
    };
    for mode in [0o644, 0o640, 0o604, 0o620] {
        set_mode(mode);
        refused(&format!("{mode:o}"), "accessible to other users");
    }
    set_mode(0o600);
    std::fs::write(&path, "c2hvcnQ=\n").unwrap();
    refused("short key", "keygen-encryption");
    std::fs::remove_file(&path).unwrap();
    refused("missing file", "cannot read");
    std::fs::create_dir(&path).unwrap();
    set_mode(0o700);
    refused("directory", "cannot read");

    // The single-use registration token was not spent.
    assert!(mock.state.lock().unwrap().registrations.is_empty());
    assert!(!mock.config().exists());
}
