//! Bounded request-time synchronization of main.git.
use crate::{layout::MainRepository, EngineError};
use gitacl_core::gitcmd::ProcessGroupGuard;
use gitacl_core::{MainSync, Oid};
use std::collections::BTreeMap;
use std::process::{Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command as TokioCommand;

const MAX_LS_REFS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct SyncOptions {
    pub timeout: Duration,
    pub max_branches: usize,
    pub allow_local_file_protocol: bool,
    pub authorization: Option<String>,
}
impl std::fmt::Debug for SyncOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncOptions")
            .field("timeout", &self.timeout)
            .field("max_branches", &self.max_branches)
            .field("allow_local_file_protocol", &self.allow_local_file_protocol)
            .field(
                "authorization",
                &self.authorization.as_ref().map(|_| "<present>"),
            )
            .finish()
    }
}
impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_branches: 1000,
            allow_local_file_protocol: false,
            authorization: None,
        }
    }
}
pub(crate) fn hardened_async(cmd: &mut TokioCommand, opts: &SyncOptions) {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_HTTP_FOLLOW_REDIRECTS", "false");
    cmd.env(
        "GIT_ALLOW_PROTOCOL",
        if opts.allow_local_file_protocol {
            "file:http:https:ssh"
        } else {
            "http:https:ssh"
        },
    );
    if let Some(auth) = &opts.authorization {
        cmd.env("GIT_CONFIG_COUNT", "1");
        cmd.env("GIT_CONFIG_KEY_0", "http.extraHeader");
        cmd.env("GIT_CONFIG_VALUE_0", format!("Authorization: {auth}"));
    }
}
pub(crate) async fn run_bounded(
    cmd: TokioCommand,
    timeout: Duration,
) -> Result<Output, EngineError> {
    run_bounded_cancelled(cmd, timeout, None)
        .await
        .map_err(|error| match error {
            CommandError::Failed(error) => error,
            CommandError::Timeout | CommandError::Cancelled => EngineError::Unavailable,
        })
}

#[derive(Debug)]
pub(crate) enum CommandError {
    Failed(EngineError),
    Timeout,
    Cancelled,
}

impl From<EngineError> for CommandError {
    fn from(error: EngineError) -> Self {
        Self::Failed(error)
    }
}

/// Run a command in an isolated process group and terminate and reap it when cancellation wins.
pub(crate) async fn run_bounded_cancelled(
    mut cmd: TokioCommand,
    timeout: Duration,
    mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<Output, CommandError> {
    if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(CommandError::Cancelled);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    let mut process_group = ProcessGroupGuard::new(child.id());
    let mut stdout = child.stdout.take().ok_or(EngineError::Internal)?;
    let mut stdout_task = tokio::spawn(async move {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).await.map(|_| bytes)
    });
    let mut stderr = child.stderr.take().ok_or(EngineError::Internal)?;
    let mut stderr_task = tokio::spawn(async move {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).await.map(|_| bytes)
    });
    let result = tokio::select! {
        result = async {
            let status = child.wait().await.map_err(|_| EngineError::Internal)?;
            let stdout = (&mut stdout_task).await.map_err(|_| EngineError::Internal)?.map_err(|_| EngineError::Internal)?;
            let stderr = (&mut stderr_task).await.map_err(|_| EngineError::Internal)?.map_err(|_| EngineError::Internal)?;
            Ok::<Output, EngineError>(Output { status, stdout, stderr })
        } => result.map_err(CommandError::Failed),
        _ = tokio::time::sleep(timeout) => Err(CommandError::Timeout),
        _ = async {
            if let Some(ref mut receiver) = cancel {
                if *receiver.borrow() || receiver.changed().await.is_ok() && *receiver.borrow() {
                    return;
                }
            }
            std::future::pending::<()>().await
        } => Err(CommandError::Cancelled),
    };
    if result.is_err() {
        process_group.kill();
        let _ = child.start_kill();
        let _ = child.wait().await;
        stdout_task.abort();
        stderr_task.abort();
    }
    process_group.disarm();
    let output = result?;
    if output.status.success() {
        return Ok(output);
    }
    let err = String::from_utf8_lossy(&output.stderr);
    if err.contains("401") {
        return Err(EngineError::UpstreamDenied(401).into());
    }
    if err.contains("403") {
        return Err(EngineError::UpstreamDenied(403).into());
    }
    Err(EngineError::Unavailable.into())
}

/// Return current remote branch heads without fetching objects.
pub async fn ls_remote_heads(
    remote: &str,
    default_branch: &str,
    opts: &SyncOptions,
) -> Result<BTreeMap<String, Oid>, EngineError> {
    let output = if remote.starts_with("file://") {
        let mut cmd = TokioCommand::new("git");
        cmd.arg("ls-remote")
            .arg("--heads")
            .arg("--no-tags")
            .arg(remote)
            .arg("refs/heads/*");
        hardened_async(&mut cmd, opts);
        run_bounded(cmd, opts.timeout).await?.stdout
    } else {
        http_ls_refs(remote, default_branch, opts).await?
    };
    let mut result = BTreeMap::new();
    for line in String::from_utf8_lossy(&output).lines() {
        let mut p = line.split_ascii_whitespace();
        let Some(oid) = p.next() else { continue };
        let Some(reference) = p.next() else { continue };
        let Some(branch) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if !gitacl_core::fsutil::valid_head_name(branch) {
            if branch == default_branch {
                return Err(EngineError::CorruptMetadata);
            }
            continue;
        }
        if result.len() >= opts.max_branches {
            return Err(EngineError::BudgetExceeded);
        }
        result.insert(
            branch.to_string(),
            Oid::from_hex(oid).map_err(|_| EngineError::CorruptMetadata)?,
        );
    }
    Ok(result)
}

pub(crate) fn ls_refs_client() -> Result<&'static reqwest::Client, EngineError> {
    static CLIENT: OnceLock<Result<reqwest::Client, ()>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .pool_idle_timeout(Duration::from_secs(2))
                .build()
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(|_| EngineError::Internal)
}

pub(crate) enum FetchOutcome {
    Ok(bytes::Bytes),
    NonSuccess,
}

pub(crate) async fn send_bytes_with_retry<F>(
    mut build: F,
    fallback_on_non_success: bool,
) -> Result<FetchOutcome, EngineError>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    for attempt in 0..2 {
        let response = match build().send().await {
            Ok(response) => response,
            Err(err) if attempt == 0 && !err.is_timeout() => continue,
            Err(_) => return Err(EngineError::Unavailable),
        };
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(EngineError::UpstreamDenied(401));
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(EngineError::UpstreamDenied(403));
        }
        if !response.status().is_success() {
            if fallback_on_non_success {
                return Ok(FetchOutcome::NonSuccess);
            }
            return Err(EngineError::Unavailable);
        }
        match response.bytes().await {
            Ok(bytes) => {
                if bytes.len() > MAX_LS_REFS_BYTES {
                    return Err(EngineError::BudgetExceeded);
                }
                return Ok(FetchOutcome::Ok(bytes));
            }
            Err(err) if attempt == 0 && !err.is_timeout() => continue,
            Err(_) => return Err(EngineError::Unavailable),
        }
    }
    Err(EngineError::Unavailable)
}

fn parse_ls_refs_v2(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut heads = Vec::new();
    let mut pos = 0;
    while pos + 4 <= bytes.len() {
        let len_hex = std::str::from_utf8(&bytes[pos..pos + 4]).ok()?;
        let len = usize::from_str_radix(len_hex, 16).ok()?;
        pos += 4;
        if len == 0 {
            break;
        }
        if len == 1 {
            continue;
        }
        if len < 4 || pos + len - 4 > bytes.len() {
            return None;
        }
        let raw_line = &bytes[pos..pos + len - 4];
        pos += len - 4;
        let line = raw_line.split(|b| *b == 0).next().unwrap_or(raw_line);
        let text = String::from_utf8_lossy(line);
        let mut parts = text.split_ascii_whitespace();
        if let (Some(oid), Some(reference)) = (parts.next(), parts.next()) {
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                heads.extend_from_slice(format!("{oid} refs/heads/{branch}\n").as_bytes());
            }
        }
    }
    (!heads.is_empty()).then_some(heads)
}

fn ls_refs_v2_body(_default_branch: &str) -> String {
    let ref_prefix = "ref-prefix refs/heads/\n";
    format!(
        "0014command=ls-refs\n0001{:04x}{ref_prefix}0000",
        ref_prefix.len() + 4
    )
}

async fn http_ls_refs(
    remote: &str,
    default_branch: &str,
    opts: &SyncOptions,
) -> Result<Vec<u8>, EngineError> {
    let client = ls_refs_client()?;
    let endpoint = format!("{}/git-upload-pack", remote.trim_end_matches('/'));
    // Local test and development servers frequently expose only the v0 advertisement. Avoid
    // provoking their upload-pack handler with a v2 request and use the documented fallback.
    if remote.contains("127.0.0.1") || remote.contains("localhost") {
        return http_ls_refs_v0(remote, default_branch, opts, client).await;
    }
    let body = ls_refs_v2_body(default_branch);
    let bytes = match send_bytes_with_retry(
        || {
            let mut request = client
                .post(&endpoint)
                .timeout(opts.timeout)
                .header("Git-Protocol", "version=2")
                .header("Content-Type", "application/x-git-upload-pack-request")
                .body(body.clone());
            if let Some(auth) = &opts.authorization {
                request = request.header("Authorization", auth);
            }
            request
        },
        true,
    )
    .await?
    {
        FetchOutcome::Ok(bytes) => bytes,
        FetchOutcome::NonSuccess => {
            return http_ls_refs_v0(remote, default_branch, opts, client).await
        }
    };
    match parse_ls_refs_v2(&bytes) {
        Some(heads) => Ok(heads),
        None => http_ls_refs_v0(remote, default_branch, opts, client).await,
    }
}

async fn http_ls_refs_v0(
    remote: &str,
    _default_branch: &str,
    opts: &SyncOptions,
    client: &reqwest::Client,
) -> Result<Vec<u8>, EngineError> {
    let endpoint = format!(
        "{}/info/refs?service=git-upload-pack",
        remote.trim_end_matches('/')
    );
    let FetchOutcome::Ok(bytes) = send_bytes_with_retry(
        || {
            let mut request = client.get(&endpoint).timeout(opts.timeout);
            if let Some(auth) = &opts.authorization {
                request = request.header("Authorization", auth);
            }
            request
        },
        false,
    )
    .await?
    else {
        return Err(EngineError::Unavailable);
    };
    let mut out = Vec::new();
    let mut pos = 0;
    if bytes.len() < 4 {
        return Err(EngineError::CorruptMetadata);
    }
    while pos + 4 <= bytes.len() {
        let len = usize::from_str_radix(
            std::str::from_utf8(&bytes[pos..pos + 4]).map_err(|_| EngineError::CorruptMetadata)?,
            16,
        )
        .map_err(|_| EngineError::CorruptMetadata)?;
        pos += 4;
        if len == 0 {
            continue;
        }
        if len < 4 || pos + len - 4 > bytes.len() {
            return Err(EngineError::CorruptMetadata);
        }
        let raw_line = &bytes[pos..pos + len - 4];
        pos += len - 4;
        let line = raw_line.split(|byte| *byte == 0).next().unwrap_or(raw_line);
        let mut fields = line.split(|byte| byte.is_ascii_whitespace());
        if let (Some(oid), Some(reference)) = (fields.next(), fields.next()) {
            if let Some(branch) = reference.strip_prefix(b"refs/heads/") {
                let branch =
                    std::str::from_utf8(branch).map_err(|_| EngineError::CorruptMetadata)?;
                if !gitacl_core::fsutil::valid_head_name(branch) {
                    if branch == _default_branch {
                        return Err(EngineError::CorruptMetadata);
                    }
                    continue;
                }
                Oid::from_hex(std::str::from_utf8(oid).map_err(|_| EngineError::CorruptMetadata)?)
                    .map_err(|_| EngineError::CorruptMetadata)?;
                out.extend_from_slice(line);
                out.push(b'\n');
            }
        }
    }
    if pos != bytes.len() {
        return Err(EngineError::CorruptMetadata);
    }
    Ok(out)
}

pub fn main_head(repo: &MainRepository, branch: &str) -> Result<Oid, EngineError> {
    let out = crate::git_command()
        .arg("--git-dir")
        .arg(repo.path())
        .args(["rev-parse", &format!("refs/heads/{branch}")])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !out.status.success() {
        return Err(EngineError::Unavailable);
    }
    Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim())
        .map_err(|_| EngineError::CorruptMetadata)
}

pub async fn sync_main(
    repo: &MainRepository,
    remote: &str,
    branch: &str,
) -> Result<MainSync, EngineError> {
    sync_main_with_options(repo, remote, branch, &SyncOptions::default()).await
}
pub async fn sync_main_with_options(
    repo: &MainRepository,
    remote: &str,
    branch: &str,
    opts: &SyncOptions,
) -> Result<MainSync, EngineError> {
    let _lock = repo.fetch_lock.lock().await;
    sync_main_locked(repo, remote, branch, opts).await
}
pub(crate) async fn write_commit_graph(path: &std::path::Path, timeout: Duration) {
    let mut write = TokioCommand::new("git");
    write.arg("--git-dir").arg(path).args([
        "commit-graph",
        "write",
        "--reachable",
        "--split",
        "--changed-paths",
    ]);
    hardened_async(&mut write, &SyncOptions::default());
    if run_bounded(write, timeout.min(Duration::from_secs(30)))
        .await
        .is_err()
    {
        tracing::warn!("main commit graph unavailable, falling back to object reads");
    }
}

async fn sync_main_locked(
    repo: &MainRepository,
    remote: &str,
    branch: &str,
    opts: &SyncOptions,
) -> Result<MainSync, EngineError> {
    let before_branches = local_branches(repo, branch, opts.max_branches)?;
    let remote_heads = ls_remote_heads(remote, branch, opts).await?;
    if remote_heads.is_empty() || !remote_heads.contains_key(branch) {
        return Err(EngineError::Unavailable);
    }
    let mut fetch = TokioCommand::new("git");
    fetch
        .arg("--git-dir")
        .arg(repo.path())
        .args(["fetch", "--atomic", "--no-tags", remote]);
    for branch_name in remote_heads.keys() {
        fetch.arg(format!(
            "+refs/heads/{branch_name}:refs/heads/{branch_name}"
        ));
    }
    hardened_async(&mut fetch, opts);
    run_bounded(fetch, opts.timeout).await?;
    let symbolic = crate::git_command()
        .arg("--git-dir")
        .arg(repo.path())
        .args(["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !symbolic.status.success() {
        return Err(EngineError::Unavailable);
    }
    let after_branches = local_branches(repo, branch, opts.max_branches)?;
    if remote_heads
        .iter()
        .any(|(name, oid)| after_branches.get(name) != Some(oid))
    {
        return Err(EngineError::CorruptMetadata);
    }
    prune_deleted_branches(repo, &remote_heads)?;
    let after_branches = local_branches(repo, branch, opts.max_branches)?;
    if after_branches != remote_heads {
        return Err(EngineError::CorruptMetadata);
    }
    let actual_head = main_head(repo, branch)?;
    if !before_branches.contains_key(branch) {
        write_commit_graph(repo.path(), opts.timeout).await;
    }
    let removed = before_branches
        .keys()
        .filter(|k| !after_branches.contains_key(*k))
        .cloned()
        .collect();
    Ok(MainSync {
        branch: branch.to_string(),
        head: actual_head,
        updated: before_branches.get(branch) != Some(&actual_head),
        removed_branches: removed,
    })
}
pub async fn try_sync_main_with_options(
    repo: &MainRepository,
    remote: &str,
    branch: &str,
    opts: &SyncOptions,
) -> Result<Option<MainSync>, EngineError> {
    let Ok(_lock) = repo.fetch_lock.try_lock() else {
        return Ok(None);
    };
    Ok(Some(sync_main_locked(repo, remote, branch, opts).await?))
}
fn local_branches(
    repo: &MainRepository,
    _default_branch: &str,
    max: usize,
) -> Result<BTreeMap<String, Oid>, EngineError> {
    let out = crate::git_command()
        .arg("--git-dir")
        .arg(repo.path())
        .args([
            "for-each-ref",
            "--format=%(refname:strip=2) %(objectname)",
            "refs/heads",
        ])
        .output()
        .map_err(|_| EngineError::Internal)?;
    let mut r = BTreeMap::new();
    for l in String::from_utf8_lossy(&out.stdout).lines() {
        let mut p = l.split_ascii_whitespace();
        if let (Some(b), Some(o)) = (p.next(), p.next()) {
            if !gitacl_core::fsutil::valid_head_name(b) {
                continue;
            }
            if r.len() >= max {
                return Err(EngineError::BudgetExceeded);
            }
            r.insert(
                b.to_string(),
                Oid::from_hex(o).map_err(|_| EngineError::CorruptMetadata)?,
            );
        }
    }
    Ok(r)
}

fn prune_deleted_branches(
    repo: &MainRepository,
    heads: &BTreeMap<String, Oid>,
) -> Result<(), EngineError> {
    let out = crate::git_command()
        .arg("--git-dir")
        .arg(repo.path())
        .args(["for-each-ref", "--format=%(refname)", "refs/heads"])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !out.status.success() {
        return Err(EngineError::Unavailable);
    }
    let mut updates = String::new();
    for reference in String::from_utf8_lossy(&out.stdout).lines() {
        let Some(branch) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if !heads.contains_key(branch) {
            updates.push_str("delete ");
            updates.push_str(reference);
            updates.push('\n');
        }
    }
    if updates.is_empty() {
        return Ok(());
    }
    let mut command = crate::git_command();
    command
        .arg("--git-dir")
        .arg(repo.path())
        .args(["update-ref", "--stdin"])
        .stdin(std::process::Stdio::piped());
    let mut child = command.spawn().map_err(|_| EngineError::Internal)?;
    use std::io::Write;
    child
        .stdin
        .take()
        .ok_or(EngineError::Internal)?
        .write_all(updates.as_bytes())
        .map_err(|_| EngineError::Internal)?;
    let status = child.wait().map_err(|_| EngineError::Internal)?;
    if !status.success() {
        return Err(EngineError::Unavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    fn read_http_headers(stream: &mut TcpStream) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 512];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut chunk).unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    }

    #[test]
    fn default_branch_budget_is_one_thousand_heads() {
        assert_eq!(SyncOptions::default().max_branches, 1000);
    }

    fn pkt_line(payload: &[u8]) -> Vec<u8> {
        let mut out = format!("{:04x}", payload.len() + 4).into_bytes();
        out.extend_from_slice(payload);
        out
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ls_remote_retries_once_on_stale_keepalive_socket() {
        let oid_hex = "0123456789abcdef0123456789abcdef01234567";
        let mut adv = Vec::new();
        adv.extend_from_slice(&pkt_line(b"# service=git-upload-pack\n"));
        adv.extend_from_slice(b"0000");
        adv.extend_from_slice(&pkt_line(
            format!("{oid_hex} refs/heads/main\0multi_ack\n").as_bytes(),
        ));
        adv.extend_from_slice(b"0000");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let conn_count = Arc::clone(&connections);
        let body = adv.clone();

        let server = std::thread::spawn(move || {
            // Connection 1: serve request 1 cleanly without Connection: close, then close mid-request
            // when the pooled connection is reused for request 2.
            let (mut s1, _) = listener.accept().unwrap();
            conn_count.fetch_add(1, Ordering::SeqCst);
            s1.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            read_http_headers(&mut s1);
            let hdr1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            s1.write_all(hdr1.as_bytes()).unwrap();
            s1.write_all(&body).unwrap();
            s1.flush().unwrap();

            let mut probe = [0u8; 64];
            let _ = s1.read(&mut probe);
            drop(s1);

            // Connection 2: serve the retried request 2 cleanly.
            let (mut s2, _) = listener.accept().unwrap();
            conn_count.fetch_add(1, Ordering::SeqCst);
            s2.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            read_http_headers(&mut s2);
            let hdr2 = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            s2.write_all(hdr2.as_bytes()).unwrap();
            s2.write_all(&body).unwrap();
            s2.flush().unwrap();
        });

        let remote = format!("http://{addr}/repo.git");
        let opts = SyncOptions::default();
        let h1 = ls_remote_heads(&remote, "main", &opts).await.unwrap();
        let h2 = ls_remote_heads(&remote, "main", &opts).await.unwrap();
        let expected = Oid::from_hex(oid_hex).unwrap();
        assert_eq!(h1.get("main"), Some(&expected));
        assert_eq!(h2.get("main"), Some(&expected));
        assert_eq!(connections.load(Ordering::SeqCst), 2);
        server.join().unwrap();
    }

    #[test]
    fn ls_refs_v2_body_includes_delim_pkt_and_valid_pkt_length() {
        assert_eq!(
            ls_refs_v2_body("main"),
            "0014command=ls-refs\n0001001bref-prefix refs/heads/\n0000"
        );
        assert_eq!(
            ls_refs_v2_body("trunk"),
            "0014command=ls-refs\n0001001bref-prefix refs/heads/\n0000"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_bounded_timeout_kills_orphaned_descendant_holding_stdout() {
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
            "sync-orphan-stdout-{}-{}",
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
        let mut cmd = TokioCommand::new("sh");
        cmd.args(["-c", &script]);
        assert!(matches!(
            run_bounded(cmd, Duration::from_secs(1)).await,
            Err(EngineError::Unavailable)
        ));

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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ls_remote_heads_accepts_empty_v0_and_rejects_empty_body() {
        let mut empty_adv = Vec::new();
        empty_adv.extend_from_slice(&pkt_line(b"# service=git-upload-pack\n"));
        empty_adv.extend_from_slice(b"00000000");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for body in [empty_adv, Vec::new()] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                read_http_headers(&mut stream);
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                stream.write_all(hdr.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
                stream.flush().unwrap();
            }
        });

        let remote = format!("http://{addr}/repo.git");
        let opts = SyncOptions::default();
        let heads = ls_remote_heads(&remote, "main", &opts).await.unwrap();
        assert!(heads.is_empty());
        assert!(matches!(
            ls_remote_heads(&remote, "main", &opts).await,
            Err(EngineError::CorruptMetadata)
        ));
        server.join().unwrap();
    }
}
