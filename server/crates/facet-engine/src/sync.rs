//! Bounded request-time synchronization of main.git.
use crate::{layout::MainRepository, EngineError};
use gitacl_core::{MainSync, Oid};
use std::collections::BTreeMap;
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use tokio::process::Command as TokioCommand;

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
    let mut cmd = TokioCommand::new("git");
    cmd.arg("ls-remote").arg("--heads").arg(remote);
    hardened_async(&mut cmd, opts);
    let out = run_bounded(cmd, opts.timeout).await?;
    let mut result = BTreeMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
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

pub fn main_head(repo: &MainRepository, branch: &str) -> Result<Oid, EngineError> {
    let out = Command::new("git")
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
    let out = Command::new("git")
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
