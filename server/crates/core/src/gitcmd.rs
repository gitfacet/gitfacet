//! Spawning `git` from the gateway (SEC-05, SEC-20, SEC-21): cleared environment,
//! host configuration ignored, protocols and redirects constrained, process killed on drop,
//! timeout bounded by `GITACL_GIT_TIMEOUT_SECS`.

use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::secret::Secret;

/// Default maximum duration of a `git` command (seconds).
pub const DEFAULT_GIT_TIMEOUT_SECS: u64 = 120;
static TIMEOUT_SECS: AtomicU64 = AtomicU64::new(DEFAULT_GIT_TIMEOUT_SECS);

/// Set once at startup from configuration.
pub fn set_timeout(secs: u64) {
    TIMEOUT_SECS.store(secs.max(1), Ordering::SeqCst);
}

pub fn timeout() -> Duration {
    Duration::from_secs(TIMEOUT_SECS.load(Ordering::SeqCst))
}

/// Host environment variables forwarded to `git`; everything else is stripped.
const KEPT_ENV: &[&str] = &["PATH", "HOME", "SSL_CERT_FILE", "SSL_CERT_DIR"];

/// Settings enforced on every command (`GIT_CONFIG_COUNT`).
const HARDENED: &[(&str, &str)] = &[
    ("gc.auto", "0"),
    ("core.fsmonitor", "false"),
    ("core.hooksPath", "/dev/null"),
    ("receive.autogc", "false"),
    ("http.followRedirects", "false"),
    ("protocol.file.allow", "never"),
    ("protocol.ext.allow", "never"),
    ("credential.helper", ""),
];

/// Kills the Unix process group led by `pid` (`pid > 0 && pid <= i32::MAX as u32`).
#[cfg(unix)]
pub fn kill_child_process_group(pid: u32) {
    if pid > 0 && pid <= i32::MAX as u32 {
        // SAFETY: the range check prevents the special process-group targets 0 and -1.
        unsafe {
            let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
}

/// No-op on non-Unix targets where process-group signalling is unavailable.
#[cfg(not(unix))]
pub fn kill_child_process_group(_pid: u32) {}

/// Drop guard that kills an isolated child process group unless disarmed after reaping.
pub struct ProcessGroupGuard(Option<u32>);

impl ProcessGroupGuard {
    /// Creates a guard tracking `pid` as the leader of an isolated process group.
    pub fn new(pid: Option<u32>) -> Self {
        Self(pid)
    }

    /// Disarms the guard once the child has exited cleanly or been reaped.
    pub fn disarm(&mut self) {
        self.0 = None;
    }

    /// Immediately terminates the tracked process group while keeping the guard reusable until disarmed.
    pub fn kill(&mut self) {
        if let Some(pid) = self.0 {
            kill_child_process_group(pid);
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            kill_child_process_group(pid);
        }
    }
}

/// Isolated `git --git-dir <dir>`; `auth` (`Authorization` header to upstream) is passed via
/// environment, never via command-line arguments.
pub fn git_command(dir: &Path, auth: Option<&Secret>) -> Command {
    let mut c = Command::new("git");
    #[cfg(unix)]
    c.process_group(0);
    c.arg("--git-dir").arg(dir);
    c.env_clear();
    for k in KEPT_ENV {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    c.env("LANG", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "http:https");
    let mut config: Vec<(String, String)> = HARDENED
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    if let Some(auth) = auth {
        config.push((
            "http.extraHeader".into(),
            format!("Authorization: {}", auth.expose()),
        ));
    }
    c.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (k, v)) in config.into_iter().enumerate() {
        c.env(format!("GIT_CONFIG_KEY_{i}"), k)
            .env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
    c.stdin(Stdio::null()).kill_on_drop(true);
    c
}

/// Input to a command.
pub enum Input<'a> {
    None,
    Bytes(&'a [u8]),
    /// Pre-positioned file (received pack).
    File(std::fs::File),
}

/// Runs the command with the configured timeout; kills the process if exceeded.
pub async fn output(cmd: &mut Command, input: Input<'_>) -> Result<Output> {
    output_within(cmd, input, timeout()).await
}

async fn output_within(cmd: &mut Command, input: Input<'_>, limit: Duration) -> Result<Output> {
    #[cfg(unix)]
    cmd.process_group(0);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let bytes = match input {
        Input::None => {
            cmd.stdin(Stdio::null());
            None
        }
        Input::Bytes(b) => {
            cmd.stdin(Stdio::piped());
            Some(b.to_vec())
        }
        Input::File(f) => {
            cmd.stdin(Stdio::from(f));
            None
        }
    };
    let mut child = cmd.spawn().context("spawning git")?;
    let mut process_group = ProcessGroupGuard::new(child.id());
    let mut stdout = child.stdout.take().context("capturing git stdout")?;
    let stdout_task = tokio::spawn(async move {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).await.map(|_| bytes)
    });
    let mut stderr = child.stderr.take().context("capturing git stderr")?;
    let stderr_task = tokio::spawn(async move {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).await.map(|_| bytes)
    });
    let writer = match (bytes, child.stdin.take()) {
        (Some(b), Some(mut stdin)) => Some(tokio::spawn(async move {
            let r = stdin.write_all(&b).await;
            drop(stdin);
            r
        })),
        _ => None,
    };
    let stdout_abort = stdout_task.abort_handle();
    let stderr_abort = stderr_task.abort_handle();
    let writer_abort = writer.as_ref().map(|w| w.abort_handle());
    let wait_all = async {
        let status = child.wait().await?;
        if let Some(w) = writer {
            let _ = w.await;
        }
        let stdout = stdout_task.await.context("reading git stdout")??;
        let stderr = stderr_task.await.context("reading git stderr")??;
        Ok::<Output, anyhow::Error>(Output {
            status,
            stdout,
            stderr,
        })
    };
    match tokio::time::timeout(limit, wait_all).await {
        Ok(Ok(out)) => {
            process_group.disarm();
            Ok(out)
        }
        Ok(Err(err)) => {
            process_group.kill();
            let _ = child.start_kill();
            let _ = child.wait().await;
            process_group.disarm();
            if let Some(w) = writer_abort {
                w.abort();
            }
            stdout_abort.abort();
            stderr_abort.abort();
            Err(err)
        }
        Err(_) => {
            process_group.kill();
            let _ = child.start_kill();
            let _ = child.wait().await;
            process_group.disarm();
            if let Some(w) = writer_abort {
                w.abort();
            }
            stdout_abort.abort();
            stderr_abort.abort();
            bail!("git: timeout of {limit:?} exceeded")
        }
    }
}

/// Like [`output`], failing if exit status is non-zero (includes args and truncated stderr,
/// never the environment).
pub async fn run(cmd: &mut Command, input: Input<'_>) -> Result<Vec<u8>> {
    let out = output(cmd, input).await?;
    if !out.status.success() {
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .skip(2)
            .take(3)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(300)
                .collect::<String>()
        );
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn environment_is_cleared_and_hardened() {
        let dir = std::env::temp_dir();
        let c = git_command(&dir, Some(&Secret::new("Basic abc")));
        let envs: Vec<(String, Option<String>)> = c
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let get = |k: &str| {
            envs.iter()
                .find(|(n, _)| n == k)
                .and_then(|(_, v)| v.clone())
        };
        assert_eq!(get("GIT_ALLOW_PROTOCOL").as_deref(), Some("http:https"));
        let n: usize = get("GIT_CONFIG_COUNT").unwrap().parse().unwrap();
        let keys: Vec<String> = (0..n)
            .map(|i| get(&format!("GIT_CONFIG_KEY_{i}")).unwrap())
            .collect();
        for k in [
            "http.followRedirects",
            "protocol.file.allow",
            "core.hooksPath",
            "core.fsmonitor",
            "http.extraHeader",
        ] {
            assert!(keys.iter().any(|x| x == k), "{k}");
        }
        // The token is never passed as an argument.
        assert!(!c
            .as_std()
            .get_args()
            .any(|a| a.to_string_lossy().contains("abc")));
        // Run a Git alias that prints the actual child environment. This verifies env_clear
        // without mutating the test process environment or racing other tests.
        let mut env_cmd = git_command(&dir, None);
        env_cmd.args(["-c", "alias.print-env=!env", "print-env"]);
        let env_out = output(&mut env_cmd, Input::None).await.unwrap();
        assert!(env_out.status.success());
        let env_text = String::from_utf8_lossy(&env_out.stdout);
        let unexpected: Vec<&str> = env_text
            .lines()
            .filter_map(|line| line.split_once('=').map(|(key, _)| key))
            .filter(|key| {
                !KEPT_ENV.contains(key)
                    && !key.starts_with("GIT_CONFIG_")
                    && !matches!(
                        *key,
                        "PWD"
                            | "OLDPWD"
                            | "SHLVL"
                            | "_"
                            | "LANG"
                            | "GIT_TERMINAL_PROMPT"
                            | "GIT_ALLOW_PROTOCOL"
                            | "GIT_DIR"
                            | "GIT_EXEC_PATH"
                            | "GIT_PREFIX"
                            | "__CF_USER_TEXT_ENCODING"
                    )
            })
            .collect();
        assert!(
            unexpected.is_empty(),
            "inherited environment leaked into git child: {unexpected:?}"
        );
        let mut version_cmd = git_command(&dir, Some(&Secret::new("Basic abc")));
        let out = output(version_cmd.arg("--version"), Input::None)
            .await
            .unwrap();
        assert!(out.status.success());
    }

    #[tokio::test]
    async fn timeout_kills_the_process() {
        let mut c = Command::new("sleep");
        c.arg("30").kill_on_drop(true);
        let t = std::time::Instant::now();
        assert!(output_within(&mut c, Input::None, Duration::from_secs(1))
            .await
            .is_err());
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_the_process_group() {
        fn process_gone(pid: u32) -> bool {
            if pid == 0 {
                return true;
            }
            let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
            if result == 0 {
                return false;
            }
            let errno = unsafe {
                #[cfg(target_os = "macos")]
                {
                    *libc::__error()
                }
                #[cfg(any(target_os = "linux", target_os = "android"))]
                {
                    *libc::__errno_location()
                }
            };
            errno == libc::ESRCH
        }

        let marker = std::env::temp_dir().join(format!(
            "gitcmd-process-group-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let script = format!(
            "sleep 300 & descendant=$!; printf '%s %s\\n' $$ $descendant > '{}'; wait",
            marker.display()
        );
        let mut c = Command::new("sh");
        c.args(["-c", &script]);
        assert!(output_within(&mut c, Input::None, Duration::from_secs(1))
            .await
            .is_err());

        let mut pids = None;
        for _ in 0..100 {
            if let Ok(contents) = std::fs::read_to_string(&marker) {
                pids = contents
                    .split_whitespace()
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()
                    .and_then(|pids| (pids.len() == 2).then_some((pids[0], pids[1])));
                if pids.is_some() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (child_pid, descendant_pid) = pids.expect("shell recorded both process IDs");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline
            && (!process_gone(child_pid) || !process_gone(descendant_pid))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            process_gone(child_pid),
            "shell process {child_pid} survived"
        );
        assert!(
            process_gone(descendant_pid),
            "background process {descendant_pid} survived"
        );
        let _ = std::fs::remove_file(marker);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_bounds_orphaned_descendant_holding_stdout() {
        fn process_gone(pid: u32) -> bool {
            if pid == 0 {
                return true;
            }
            let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
            if result == 0 {
                return false;
            }
            let errno = unsafe {
                #[cfg(target_os = "macos")]
                {
                    *libc::__error()
                }
                #[cfg(any(target_os = "linux", target_os = "android"))]
                {
                    *libc::__errno_location()
                }
            };
            errno == libc::ESRCH
        }

        let marker = std::env::temp_dir().join(format!(
            "gitcmd-orphan-stdout-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let script = format!(
            "sleep 300 & descendant=$!; printf '%s\\n' $descendant > '{}'; exit 0",
            marker.display()
        );
        let mut c = Command::new("sh");
        c.args(["-c", &script]);
        assert!(output_within(&mut c, Input::None, Duration::from_secs(1))
            .await
            .is_err());

        let contents = std::fs::read_to_string(&marker).expect("shell recorded descendant pid");
        let descendant_pid: u32 = contents.trim().parse().expect("valid descendant pid");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !process_gone(descendant_pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            process_gone(descendant_pid),
            "orphaned stdout holder {descendant_pid} survived timeout"
        );
        let _ = std::fs::remove_file(marker);
    }
}
