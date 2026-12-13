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
fn legacy_store_migrates_when_saved() {
    let d = temp_dir("migration");
    let git = d.join("gitconfig");
    std::fs::write(
        d.join("hosts.json"),
        serde_json::to_vec(&json!({"hosts":{"https://git.test":host("legacy@example.test")}}))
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
    assert_eq!(v["hosts"][0]["profile"], "legacy@example.test");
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
    use std::io::Write;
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
    let _ = std::fs::remove_dir_all(d);
}
