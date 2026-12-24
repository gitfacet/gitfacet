//! Container executor: argument safety with a recording fake engine, and a real one on request.
mod common;
use common::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

/// Stands in for `docker`: records every command line, and runs the job on this machine.
const FAKE_ENGINE: &str = r#"#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" | tr '\n' ' ' >>"$FAKE_STATE/argv"; echo >>"$FAKE_STATE/argv"
case $1 in
  version) exit 0 ;;
  info)
    if [[ -e "$FAKE_STATE/security-options" ]]; then cat "$FAKE_STATE/security-options"; else exit 1; fi ;;
  image) exit 1 ;;
  pull) exit 0 ;;
  create)
    for arg in "$@"; do
      case $arg in --volume=*) v=${arg#--volume=}; printf %s "${v%%:/work*}" >"$FAKE_STATE/work" ;; esac
    done
    printf %s "${@: -1}" >"$FAKE_STATE/prelude"
    if [[ -e "$FAKE_STATE/fail-create" ]]; then echo "no space left" >&2; exit 125; fi ;;
  start)
    work=$(<"$FAKE_STATE/work"); prelude=$(<"$FAKE_STATE/prelude")
    cd "$work/source"
    exec env -i PATH="$PATH" HOME="$work/home" bash -c "${prelude//\/work\//$work/}" ;;
  rm) echo "$*" >>"$FAKE_STATE/removed" ;;
esac
"#;

struct Fake {
    mock: Mock,
    state: PathBuf,
}

impl Fake {
    fn new(engine: &str) -> Self {
        let mock = Mock::start();
        let state = mock.dir.path().join("fake");
        std::fs::create_dir(&state).unwrap();
        let program = state.join(engine);
        std::fs::write(&program, FAKE_ENGINE).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        mock.register(&[]);
        Self { mock, state }
    }

    fn run(&self, args: &[&str]) {
        let path = format!(
            "{}:{}",
            self.state.display(),
            std::env::var("PATH").unwrap()
        );
        let output = self
            .mock
            .runner(&["run", "--once"])
            .args(args)
            .env("PATH", path)
            .env("FAKE_STATE", &self.state)
            .output()
            .unwrap();
        assert_ok(&output);
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.state.join(name)).unwrap_or_default()
    }
}

#[test]
fn no_secret_reaches_the_engine_command_line() {
    let fake = Fake::new("podman");
    let mock = &fake.mock;
    mock.offer(
        r#"cat hello.txt; echo "${#KEY} $PLAIN"; [[ -n "$GITFACET_ID_TOKEN" ]]"#,
        json!({
            "image": "registry.example/ci:1",
            "env": { "PLAIN": "plain-value" },
            "allowlist_json": ["KEY"],
            "sealed_secrets": { "KEY": mock.seal("line-one\nline-two") },
        }),
    );
    fake.run(&["--executor", "podman"]);
    let (conclusion, logs) = mock.callback();
    assert_eq!(
        (conclusion.as_str(), logs.as_str()),
        ("success", "hello from the repo\n17 plain-value\n")
    );

    let argv = fake.read("argv");
    assert!(argv.contains("pull --quiet registry.example/ci:1"));
    assert!(argv.contains("--cap-drop=ALL"));
    // Only Docker is asked whether it is rootless.
    assert!(!argv.lines().any(|line| line.starts_with("info ")));
    for hidden in [
        "line-one",
        "line-two",
        "plain-value",
        GIT_TOKEN,
        ID_TOKEN,
        CALLBACK_TOKEN,
    ] {
        assert!(!argv.contains(hidden), "{hidden} in argv");
    }
    assert!(fake.read("removed").contains("rm --force --volumes gfct-"));
    assert_eq!(
        mock.state.lock().unwrap().polls[0]["capabilities"]["docker"],
        true
    );
    // A long-lived runner keeps its identity.
    assert!(mock.config().exists());
    mock.assert_no_job_left_behind();
}

#[test]
fn container_is_removed_when_it_cannot_be_created() {
    let fake = Fake::new("docker");
    std::fs::write(fake.state.join("fail-create"), "").unwrap();
    fake.mock.offer("true", json!({}));
    fake.run(&[]);
    let (conclusion, logs) = fake.mock.callback();
    assert_eq!(conclusion, "failure");
    assert!(logs.contains("no space left"), "{logs}");
    assert!(fake.read("removed").contains("gfct-"));
    fake.mock.assert_no_job_left_behind();
}

#[test]
fn container_user_follows_the_docker_mode() {
    // SAFETY: these calls have no preconditions and cannot fail.
    let own = unsafe { format!("--user={}:{}", libc::geteuid(), libc::getegid()) };
    for (security_options, user) in [
        (
            Some("name=seccomp,profile=builtin\nname=rootless\nname=cgroupns\n"),
            "--user=0:0",
        ),
        (Some("name=seccomp,profile=builtin\n"), own.as_str()),
        // `docker info` fails.
        (None, own.as_str()),
    ] {
        let fake = Fake::new("docker");
        if let Some(options) = security_options {
            std::fs::write(fake.state.join("security-options"), options).unwrap();
        }
        fake.mock.offer("cat hello.txt", json!({}));
        fake.run(&[]);
        assert_eq!(
            fake.mock.callback(),
            ("success".to_owned(), "hello from the repo\n".to_owned())
        );
        let argv = fake.read("argv");
        let create = argv.lines().find(|l| l.starts_with("create ")).unwrap();
        let users: Vec<&str> = create
            .split(' ')
            .filter(|a| a.starts_with("--user"))
            .collect();
        assert_eq!(users, [user], "{security_options:?}");
        assert!(create.contains("--cap-drop=ALL"));
        let infos = argv.lines().filter(|l| l.starts_with("info ")).count();
        assert_eq!(infos, 1, "{argv}");
        fake.mock.assert_no_job_left_behind();
    }
}

/// `GFCT_TEST_IMAGE=debian:bookworm-slim GFCT_TEST_WORK_DIR=$HOME/tmp cargo test -- --ignored`
#[test]
#[ignore = "needs a container engine and an image with bash"]
fn real_engine_runs_a_hardened_container() {
    let image = std::env::var("GFCT_TEST_IMAGE").expect("GFCT_TEST_IMAGE");
    let engine = std::env::var("GFCT_TEST_ENGINE").unwrap_or_else(|_| "docker".into());
    let work =
        tempfile::tempdir_in(std::env::var("GFCT_TEST_WORK_DIR").expect("GFCT_TEST_WORK_DIR"))
            .unwrap();
    let mock = Mock::start();
    mock.register(&[]);
    mock.offer(
        r#"cat hello.txt
[[ "$KEY" == $'line-one\nline-two' ]] && echo "secret is exact"
touch built "$HOME/x" && echo "work is writable"
touch /etc/x 2>/dev/null || echo "rootfs is read-only"
grep -E '^(CapEff|NoNewPrivs)' /proc/self/status
printf '#!/bin/sh\necho tmp is executable\n' >/tmp/t && chmod +x /tmp/t && /tmp/t
tr '\0' '\n' </proc/1/environ | grep -c line-one || true
echo err >&2; exit 3"#,
        json!({ "image": image, "allowlist_json": ["KEY"], "sealed_secrets": { "KEY": mock.seal("line-one\nline-two") } }),
    );
    let output = mock
        .runner(&["run", "--once", "--executor", &engine])
        .env("GFCT_RUNNER_WORK_DIR", work.path())
        .output()
        .unwrap();
    assert_ok(&output);
    let (conclusion, logs) = mock.callback();
    assert_eq!(
        logs,
        "hello from the repo\nsecret is exact\nwork is writable\nrootfs is read-only\n\
         CapEff:\t0000000000000000\nNoNewPrivs:\t1\ntmp is executable\n0\nerr\n"
    );
    assert_eq!(conclusion, "failure");
    assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 0);
    let left = Command::new(engine)
        .args([
            "ps",
            "-aq",
            "--filter",
            &format!("label=com.gitfacet.runner.job={JOB_ID}"),
        ])
        .output()
        .unwrap();
    assert!(left.stdout.is_empty());
}
