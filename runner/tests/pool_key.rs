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
fn an_unsafe_or_invalid_key_file_is_refused_before_registration() {
    let mock = Mock::start();
    let path = mock.dir.path().join("pool.key");
    public_key(&keygen(&path));
    let private = std::fs::read_to_string(&path).unwrap();
    let refused = |mode: u32, message: &str| {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let output = mock
            .runner(&["register", "--url", &mock.url, "--name", "x"])
            .args(["--token", REGISTRATION_TOKEN, "--encryption-key-file"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{mode:o}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{mode:o}: {stderr}");
        assert!(!stderr.contains(private.trim()));
    };
    for mode in [0o640, 0o604, 0o620] {
        refused(mode, "accessible to other users");
    }
    std::fs::write(&path, "c2hvcnQ=\n").unwrap();
    refused(0o600, "keygen-encryption");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    refused(0o700, "cannot read");

    // The single-use registration token was not spent.
    assert!(mock.state.lock().unwrap().registrations.is_empty());
    assert!(!mock.config().exists());
}
