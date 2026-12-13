use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("gfct-multi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}
fn run(args: &[&str], config: &Path, git: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(args)
        .env("GF_CONFIG_DIR", config)
        .env("GIT_CONFIG_GLOBAL", git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}
fn jwt(email: &str) -> String {
    let payload = URL_SAFE_NO_PAD.encode(format!(
        r#"{{"iss":"https://idp.test","aud":"cli","email":"{email}","exp":4102444800}}"#
    ));
    format!("h.{payload}.s")
}
fn host(email: &str) -> serde_json::Value {
    json!({"issuer":"https://idp.test","client_id":"cli","token_endpoint":"https://idp.test/token","id_token":jwt(email),"refresh_token":"refresh","email":email})
}

#[test]
fn erase_updates_active_profile_without_flat_fields() {
    let d = temp_dir("erase");
    let git = d.join("gitconfig");
    std::fs::write(
        d.join("hosts.json"),
        serde_json::to_vec(&json!({
            "hosts": {
                "https://git.test": {
                    "active": "work@example.test",
                    "profiles": {
                        "work@example.test": host("work@example.test")
                    }
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let out = run(
        &["auth", "whoami", "--url", "https://git.test", "--json"],
        &d,
        &git,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["hosts"][0]["profile"], "work@example.test");

    use std::io::Write;
    let mut erase = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["auth", "git-credential", "erase"])
        .env("GF_CONFIG_DIR", &d)
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    erase
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=git.test\n\n")
        .unwrap();
    let erase_out = erase.wait_with_output().unwrap();
    assert!(erase_out.status.success());

    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(d.join("hosts.json")).unwrap()).unwrap();
    let entry = &saved["hosts"]["https://git.test"];
    assert_eq!(entry["active"], "work@example.test");
    assert!(entry.get("id_token").is_none());
    assert_eq!(
        entry["profiles"]["work@example.test"]["email"],
        "work@example.test"
    );
    assert!(entry["profiles"]["work@example.test"]["id_token"].is_null());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(d.join("hosts.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn switch_and_credential_profile_selection_are_scoped() {
    let d = temp_dir("switch");
    let git = d.join("gitconfig");
    let store = json!({"hosts":{"https://git.test":{"active":"work","profiles":{"work":host("work@example.test"),"personal":host("personal@example.test")}}}});
    std::fs::write(d.join("hosts.json"), serde_json::to_vec(&store).unwrap()).unwrap();
    let out = run(&["auth", "switch", "--url", "https://git.test"], &d, &git);
    assert!(out.status.success());

    let who_switched = run(
        &["auth", "whoami", "--url", "https://git.test", "--json"],
        &d,
        &git,
    );
    assert!(who_switched.status.success());
    let switched: serde_json::Value = serde_json::from_slice(&who_switched.stdout).unwrap();
    let hosts = switched["hosts"].as_array().unwrap();
    assert_eq!(
        hosts.iter().find(|h| h["profile"] == "personal").unwrap()["active"],
        true
    );
    assert_eq!(
        hosts.iter().find(|h| h["profile"] == "work").unwrap()["active"],
        false
    );

    use std::io::Write;
    let mut active_cred = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["auth", "git-credential", "get"])
        .env("GF_CONFIG_DIR", &d)
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    active_cred
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=git.test\n\n")
        .unwrap();
    let active_out = active_cred.wait_with_output().unwrap();
    assert!(active_out.status.success());
    assert!(String::from_utf8_lossy(&active_out.stdout).contains("username=personal@example.test"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["auth", "git-credential", "get"])
        .env("GF_CONFIG_DIR", &d)
        .env("GF_PROFILE", "work")
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=git.test\n\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("username=work@example.test"));

    // whoami --profile nonexistent fails non-zero in both text and JSON modes.
    let missing_txt = run(&["auth", "whoami", "--profile", "nonexistent"], &d, &git);
    assert!(!missing_txt.status.success());
    let missing_json = run(
        &["auth", "whoami", "--profile", "nonexistent", "--json"],
        &d,
        &git,
    );
    assert!(!missing_json.status.success());

    // GF_PROFILE=nonexistent fails closed (empty stdout, warning on stderr).
    let mut bad_cred = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["auth", "git-credential", "get"])
        .env("GF_CONFIG_DIR", &d)
        .env("GF_PROFILE", "nonexistent")
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    bad_cred
        .stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=git.test\n\n")
        .unwrap();
    let bad_out = bad_cred.wait_with_output().unwrap();
    assert!(bad_out.status.success());
    assert!(bad_out.stdout.is_empty());
    assert!(!bad_out.stderr.is_empty());

    // Configure global git credential helper for https://git.test, then test logout matrix.
    let set_git = Command::new("git")
        .args([
            "config",
            "--global",
            "credential.https://git.test.helper",
            "!'gfct' auth git-credential",
        ])
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(set_git.success());

    // Logout single profile: removes only `work`, keeps `personal` active, keeps git helper.
    let out = run(
        &[
            "auth",
            "logout",
            "--url",
            "https://git.test",
            "--profile",
            "work",
        ],
        &d,
        &git,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Repeated logout --profile is idempotent and preserves remaining profiles/helper.
    let repeat_out = run(
        &[
            "auth",
            "logout",
            "--url",
            "https://git.test",
            "--profile",
            "work",
        ],
        &d,
        &git,
    );
    assert!(
        repeat_out.status.success(),
        "{}",
        String::from_utf8_lossy(&repeat_out.stderr)
    );
    let who = run(
        &["auth", "whoami", "--url", "https://git.test", "--json"],
        &d,
        &git,
    );
    assert!(who.status.success());
    let v: serde_json::Value = serde_json::from_slice(&who.stdout).unwrap();
    assert_eq!(v["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(v["hosts"][0]["profile"], "personal");
    assert_eq!(v["hosts"][0]["active"], true);
    let helper_still = Command::new("git")
        .args([
            "config",
            "--global",
            "--get-all",
            "credential.https://git.test.helper",
        ])
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(helper_still.status.success());

    // Re-add second profile then logout with --url ... --all: removes origin and unsets git helper.
    let two = json!({"hosts":{"https://git.test":{"active":"personal","profiles":{"work":host("work@example.test"),"personal":host("personal@example.test")}}}});
    std::fs::write(d.join("hosts.json"), serde_json::to_vec(&two).unwrap()).unwrap();
    let out = run(
        &["auth", "logout", "--url", "https://git.test", "--all"],
        &d,
        &git,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let who_all = run(&["auth", "whoami", "--json"], &d, &git);
    assert!(who_all.status.success());
    let v_all: serde_json::Value = serde_json::from_slice(&who_all.stdout).unwrap();
    assert_eq!(v_all["hosts"].as_array().unwrap().len(), 0);
    let helper_gone = Command::new("git")
        .args([
            "config",
            "--global",
            "--get-all",
            "credential.https://git.test.helper",
        ])
        .env("GIT_CONFIG_GLOBAL", &git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!helper_gone.status.success());

    // Three profiles: non-interactive switch requires --profile, and --profile switches active.
    let three = json!({"hosts":{"https://git.test":{"active":"personal","profiles":{"work":host("work@example.test"),"personal":host("personal@example.test"),"staging":host("staging@example.test")}}}});
    std::fs::write(d.join("hosts.json"), serde_json::to_vec(&three).unwrap()).unwrap();
    let ambiguous = run(&["auth", "switch", "--url", "https://git.test"], &d, &git);
    assert!(!ambiguous.status.success());
    let explicit = run(
        &[
            "auth",
            "switch",
            "--url",
            "https://git.test",
            "--profile",
            "staging",
        ],
        &d,
        &git,
    );
    assert!(
        explicit.status.success(),
        "{}",
        String::from_utf8_lossy(&explicit.stderr)
    );
    let who_three = run(
        &["auth", "whoami", "--url", "https://git.test", "--json"],
        &d,
        &git,
    );
    assert!(who_three.status.success());
    let v_three: serde_json::Value = serde_json::from_slice(&who_three.stdout).unwrap();
    let hosts_three = v_three["hosts"].as_array().unwrap();
    assert_eq!(
        hosts_three
            .iter()
            .find(|h| h["profile"] == "staging")
            .unwrap()["active"],
        true
    );
    assert_eq!(
        hosts_three
            .iter()
            .find(|h| h["profile"] == "personal")
            .unwrap()["active"],
        false
    );
    assert_eq!(
        hosts_three.iter().find(|h| h["profile"] == "work").unwrap()["active"],
        false
    );

    let _ = std::fs::remove_dir_all(d);
}
