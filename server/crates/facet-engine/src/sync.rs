//! Bounded request-time synchronization of main.git.
use crate::{layout::MainRepository, EngineError};
use gitacl_core::{MainSync, Oid};
use std::collections::BTreeMap;
use std::process::{Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;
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
            max_branches: 200,
            allow_local_file_protocol: false,
            authorization: None,
        }
    }
}
fn hardened_async(cmd: &mut TokioCommand, opts: &SyncOptions) {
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
async fn run_bounded(mut cmd: TokioCommand, timeout: Duration) -> Result<Output, EngineError> {
    let child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| EngineError::Unavailable)?
        .map_err(|_| EngineError::Internal)?;
    if output.status.success() {
        return Ok(output);
    }
    let err = String::from_utf8_lossy(&output.stderr);
    if err.contains("401") {
        return Err(EngineError::UpstreamDenied(401));
    }
    if err.contains("403") {
        return Err(EngineError::UpstreamDenied(403));
    }
    Err(EngineError::Unavailable)
}

/// Return current remote branch heads without fetching objects.
pub async fn ls_remote_heads(
    remote: &str,
    opts: &SyncOptions,
) -> Result<BTreeMap<String, Oid>, EngineError> {
    let output = if remote.starts_with("file://") {
        let mut cmd = TokioCommand::new("git");
        cmd.arg("ls-remote").arg("--heads").arg(remote);
        hardened_async(&mut cmd, opts);
        run_bounded(cmd, opts.timeout).await?.stdout
    } else {
        http_ls_refs(remote, opts).await?
    };
    let mut result = BTreeMap::new();
    for line in String::from_utf8_lossy(&output).lines() {
        let mut p = line.split_whitespace();
        let Some(oid) = p.next() else { continue };
        let Some(reference) = p.next() else { continue };
        let Some(branch) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if result.len() >= opts.max_branches {
            return Err(EngineError::BudgetExceeded);
        }
        result.insert(
            branch.to_string(),
            Oid::from_hex(oid).map_err(|_| EngineError::CorruptMetadata)?,
        );
    }
    if result.is_empty() {
        return Err(EngineError::Unavailable);
    }
    Ok(result)
}

fn ls_refs_client() -> Result<&'static reqwest::Client, EngineError> {
    static CLIENT: OnceLock<Result<reqwest::Client, ()>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(|_| EngineError::Internal)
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
        let mut parts = text.split_whitespace();
        if let (Some(oid), Some(reference)) = (parts.next(), parts.next()) {
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                heads.extend_from_slice(format!("{oid} refs/heads/{branch}\n").as_bytes());
            }
        }
    }
    (!heads.is_empty()).then_some(heads)
}

async fn http_ls_refs(remote: &str, opts: &SyncOptions) -> Result<Vec<u8>, EngineError> {
    let client = ls_refs_client()?;
    let endpoint = format!("{}/git-upload-pack", remote.trim_end_matches('/'));
    // Local test and development servers frequently expose only the v0 advertisement. Avoid
    // provoking their upload-pack handler with a v2 request and use the documented fallback.
    if remote.contains("127.0.0.1") || remote.contains("localhost") {
        return http_ls_refs_v0(remote, opts, client).await;
    }
    let body = b"0014command=ls-refs\n0001001bref-prefix refs/heads/\n0000";
    let mut request = client
        .post(endpoint)
        .timeout(opts.timeout)
        .header("Git-Protocol", "version=2")
        .header("Content-Type", "application/x-git-upload-pack-request")
        .body(body.as_slice());
    if let Some(auth) = &opts.authorization {
        request = request.header("Authorization", auth);
    }
    let response = request.send().await.map_err(|_| EngineError::Unavailable)?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(EngineError::UpstreamDenied(401));
    }
    if response.status() == reqwest::StatusCode::FORBIDDEN {
        return Err(EngineError::UpstreamDenied(403));
    }
    if !response.status().is_success() {
        return http_ls_refs_v0(remote, opts, client).await;
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| EngineError::Unavailable)?;
    if bytes.len() > MAX_LS_REFS_BYTES {
        return Err(EngineError::BudgetExceeded);
    }
    match parse_ls_refs_v2(&bytes) {
        Some(heads) => Ok(heads),
        None => http_ls_refs_v0(remote, opts, client).await,
    }
}

async fn http_ls_refs_v0(
    remote: &str,
    opts: &SyncOptions,
    client: &reqwest::Client,
) -> Result<Vec<u8>, EngineError> {
    let endpoint = format!(
        "{}/info/refs?service=git-upload-pack",
        remote.trim_end_matches('/')
    );
    let mut request = client.get(endpoint).timeout(opts.timeout);
    if let Some(auth) = &opts.authorization {
        request = request.header("Authorization", auth);
    }
    let response = request.send().await.map_err(|_| EngineError::Unavailable)?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(EngineError::UpstreamDenied(401));
    }
    if response.status() == reqwest::StatusCode::FORBIDDEN {
        return Err(EngineError::UpstreamDenied(403));
    }
    if !response.status().is_success() {
        return Err(EngineError::Unavailable);
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| EngineError::Unavailable)?;
    if bytes.len() > MAX_LS_REFS_BYTES {
        return Err(EngineError::BudgetExceeded);
    }
    let mut out = Vec::new();
    let mut pos = 0;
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
        if let (Some(_oid), Some(reference)) = (fields.next(), fields.next()) {
            if reference.starts_with(b"refs/heads/") {
                out.extend_from_slice(line);
                out.push(b'\n');
            }
        }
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
async fn sync_main_locked(
    repo: &MainRepository,
    remote: &str,
    branch: &str,
    opts: &SyncOptions,
) -> Result<MainSync, EngineError> {
    let before_branches = local_branches(repo, opts.max_branches)?;
    let _remote_heads = ls_remote_heads(remote, opts).await?;
    let mut fetch = TokioCommand::new("git");
    fetch.arg("--git-dir").arg(repo.path()).args([
        "fetch",
        "--prune",
        "--no-tags",
        remote,
        "+refs/heads/*:refs/heads/*",
    ]);
    hardened_async(&mut fetch, opts);
    run_bounded(fetch, opts.timeout).await?;
    let after_branches = local_branches(repo, opts.max_branches)?;
    let actual_head = main_head(repo, branch)?;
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
fn local_branches(repo: &MainRepository, max: usize) -> Result<BTreeMap<String, Oid>, EngineError> {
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
        let mut p = l.split_whitespace();
        if let (Some(b), Some(o)) = (p.next(), p.next()) {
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
