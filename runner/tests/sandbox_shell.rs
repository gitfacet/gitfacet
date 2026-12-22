//! Whole protocol against the mock control plane, with the `sandbox-shell` executor.
mod common;
use common::*;
use serde_json::json;
use std::process::Stdio;
use std::time::{Duration, Instant};

const RUN: &[&str] = &["run", "--executor", "sandbox-shell"];

fn ready() -> Mock {
    let mock = Mock::start();
    mock.register(&["--ephemeral"]);
    mock
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn polls_claims_runs_and_reports_scrubbed_logs() {
    let mock = ready();
    mock.state.lock().unwrap().poll_script = [204, 503, 204].into();
    let secret = "first-line-of-key\n\nsecond-line-of-key";
    mock.offer(
        r#"cat hello.txt
[[ "$DEPLOY_KEY" == $'first-line-of-key\n\nsecond-line-of-key' ]] && echo "secret is exact"
echo "$DEPLOY_KEY"
echo "$GITFACET_ID_TOKEN"
echo "single-use-git-token callback-token-value"
printf 'gfct:single-use-git-token' | base64
echo "mode=$MODE"
echo problem >&2"#,
        json!({
            "allowlist_json": ["DEPLOY_KEY", "NOT_SET"],
            "sealed_secrets": { "DEPLOY_KEY": mock.seal(secret) },
            "env": { "MODE": "test" },
        }),
    );
    let output = mock.runner(RUN).output().unwrap();
    assert_ok(&output);
    let (conclusion, logs) = mock.callback();
    assert_eq!(conclusion, "success", "{logs}");
    assert_eq!(
        logs,
        "gfct-runner: secret NOT_SET is declared but has no value for this runner\n\
         hello from the repo\nsecret is exact\n[REDACTED]\n\n[REDACTED]\n[REDACTED]\n\
         [REDACTED] [REDACTED]\n[REDACTED]\nmode=test\nproblem\n"
    );
    let state = mock.state.lock().unwrap();
    assert_eq!(state.polls.len(), 4);
    assert_eq!(state.polls[0]["capabilities"]["docker"], false);
    assert_eq!(state.claims, 1);
    let stderr = String::from_utf8(output.stderr).unwrap();
    for hidden in ["line-of-key", GIT_TOKEN, ID_TOKEN, CALLBACK_TOKEN] {
        assert!(!stderr.contains(hidden));
    }
    drop(state);
    // The identity of an ephemeral runner is spent, and nothing of the job remains.
    assert!(!mock.config().exists());
    mock.assert_no_job_left_behind();
}

#[test]
fn job_sees_only_the_allowed_environment() {
    let mock = ready();
    mock.offer(
        r#"compgen -e | sort | tr '\n' ' '; echo; ls "$HOME"; git config --list --show-origin | grep -i authorization || echo "no credentials"; [[ ! -e "$RUNNER_IDENTITY" ]] && echo "identity gone"
# Linux: the runner, parent of this shell, hides its tokens from processes of the same user.
if (( EUID != 0 )) && cat /proc/$PPID/environ >/dev/null 2>&1; then echo "runner is readable"; fi"#,
        json!({ "env": { "RUNNER_IDENTITY": mock.config() } }),
    );
    let output = mock
        .runner(RUN)
        .env("AWS_SECRET_ACCESS_KEY", "host-secret")
        .env("GITHUB_TOKEN", "host-token")
        .output()
        .unwrap();
    assert_ok(&output);
    let (conclusion, logs) = mock.callback();
    assert_eq!(conclusion, "success", "{logs}");
    let mut lines = logs.lines();
    let names: Vec<_> = lines.next().unwrap().split_whitespace().collect();
    // bash adds `_`, PWD, OLDPWD and SHLVL itself.
    let expected = [
        "GITFACET_ID_TOKEN",
        "HOME",
        "PATH",
        "PWD",
        "RUNNER_IDENTITY",
        "SHLVL",
        "TMPDIR",
    ];
    let names: Vec<_> = names
        .into_iter()
        .filter(|n| !["_", "OLDPWD"].contains(n))
        .collect();
    assert_eq!(names, expected);
    assert_eq!(
        lines.collect::<Vec<_>>(),
        ["no credentials", "identity gone"]
    );
}

#[test]
fn failing_command_stops_the_job_and_reports_failure() {
    let mock = ready();
    mock.state.lock().unwrap().callback_script = [500, 502].into();
    mock.offer("echo before\nfalse\necho after", json!({}));
    assert_ok(&mock.runner(RUN).output().unwrap());
    assert_eq!(mock.callback(), ("failure".into(), "before\n".into()));
}

#[test]
fn verbose_job_is_drained_and_truncated_without_leaking() {
    let mock = ready();
    let secret = "straddling-secret-value";
    mock.offer(
        // 1 MiB minus 10 bytes, then the secret across the limit, then 4 MiB more.
        "head -c 1048566 /dev/zero | tr '\\0' x\nprintf %s \"$KEY\"\nhead -c 4194304 /dev/zero | tr '\\0' y\n",
        json!({ "allowlist_json": ["KEY"], "sealed_secrets": { "KEY": mock.seal(secret) } }),
    );
    assert_ok(&mock.runner(RUN).output().unwrap());
    let (conclusion, logs) = mock.callback();
    assert_eq!(conclusion, "success");
    assert_eq!(logs.len(), 1_048_576);
    assert!(
        logs.ends_with("xx[REDACTED]"),
        "{}",
        &logs[logs.len() - 40..]
    );
}

#[test]
fn termination_cancels_the_job_and_kills_its_processes() {
    let mock = ready();
    let marker = mock.dir.path().join("survivor");
    mock.offer(
        &format!(
            "echo started\n(sleep 3; touch {}) &\nsleep 60",
            marker.display()
        ),
        json!({}),
    );
    let mut child = mock.runner(RUN).stderr(Stdio::null()).spawn().unwrap();
    wait_for("the job", || {
        std::fs::read_dir(mock.jobs_dir())
            .unwrap()
            .flatten()
            .any(|job| job.path().join("commands.sh").exists())
    });
    std::thread::sleep(Duration::from_millis(500));
    unsafe { libc::kill(i32::try_from(child.id()).unwrap(), libc::SIGTERM) };
    assert!(child.wait().unwrap().success());
    let (conclusion, logs) = mock.callback();
    assert_eq!(conclusion, "cancelled");
    assert!(logs.starts_with("started\n"), "{logs}");
    mock.assert_no_job_left_behind();
    std::thread::sleep(Duration::from_secs(3));
    assert!(!marker.exists(), "a background process outlived the job");
}

#[test]
fn long_lived_identity_is_refused_by_the_shell_executor() {
    let mock = Mock::start();
    mock.register(&[]);
    let output = mock.runner(RUN).arg("--once").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)
        .unwrap()
        .contains("--ephemeral"));
    assert!(mock.state.lock().unwrap().polls.is_empty());
}

#[test]
fn poll_timeout_exits_cleanly_and_a_revoked_runner_fails() {
    let mock = ready();
    let output = mock
        .runner(RUN)
        .args(["--poll-timeout-secs", "1"])
        .output()
        .unwrap();
    assert_ok(&output);
    assert!(mock.config().exists(), "an unused identity is kept");
    mock.state.lock().unwrap().poll_script = [401].into();
    let output = mock.runner(RUN).output().unwrap();
    assert!(!output.status.success());
}
