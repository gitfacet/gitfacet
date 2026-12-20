//! Guarded synchronization and rewrite recovery for `gfct sync`.
use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::store::{origin, Host, Store};

#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Refuse interactive recovery and prompts.
    #[arg(long)]
    pub non_interactive: bool,
    /// Emit one stable machine-readable result.
    #[arg(long)]
    pub json: bool,
    /// Expire local unreachable objects after a successful alignment.
    #[arg(long)]
    pub purge_local: bool,
}

#[derive(Debug, Serialize)]
struct SyncOutput {
    version: u8,
    status: &'static str,
    exit: u8,
    transition: Option<&'static str>,
    old_remote: Option<String>,
    new_remote: Option<String>,
    replayed: u32,
    quarantine_ref: Option<String>,
    action: &'static str,
    purge: &'static str,
}

impl SyncOutput {
    fn code(&self) -> u8 {
        self.exit
    }
}

fn output(out: &SyncOutput, json: bool) {
    if json {
        if let Ok(s) = serde_json::to_string(out) {
            println!("{s}");
        }
    } else {
        println!("{}", out.status);
        if out.exit != 0 {
            eprintln!("gfct sync: {}", out.action);
        }
    }
}

fn result(
    code: u8,
    status: &'static str,
    transition: Option<&'static str>,
    old: Option<String>,
    new: Option<String>,
    action: &'static str,
) -> SyncOutput {
    SyncOutput {
        version: 1,
        status,
        exit: code,
        transition,
        old_remote: old,
        new_remote: new,
        replayed: 0,
        quarantine_ref: None,
        action,
        purge: "not_requested",
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .with_context(|| format!("running git {}", args.join(" ")))?;
    if !out.status.success() {
        bail!("git command failed");
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
fn git_status(root: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
fn git_output(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("git executable")
}
fn oid(root: &Path, rev: &str) -> Option<String> {
    git(root, &["rev-parse", "--verify", rev])
        .ok()
        .filter(|s| s.len() == 40)
}
fn is_ancestor(root: &Path, a: &str, b: &str) -> bool {
    git_status(root, &["merge-base", "--is-ancestor", a, b])
}

fn repo_root() -> Result<PathBuf> {
    std::env::current_dir()?
        .canonicalize()?
        .pipe(|p| git(&p, &["rev-parse", "--show-toplevel"]).map(PathBuf::from))
}
trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn select_host(origin_name: &str) -> Result<Host> {
    let store = Store::load()?;
    let entry = store
        .hosts
        .get(origin_name)
        .ok_or_else(|| anyhow!("no authorized profile for origin"))?;
    let name = std::env::var("GF_PROFILE")
        .ok()
        .or_else(|| entry.active.clone())
        .ok_or_else(|| anyhow!("no active profile"))?;
    entry
        .profiles
        .get(&name)
        .cloned()
        .ok_or_else(|| anyhow!("selected profile is unavailable"))
}
fn remote_origin(url: &str) -> Result<(String, String)> {
    let raw = url.trim();
    let (origin_url, path) = if let Some(rest) = raw.strip_prefix("https://") {
        let (host, p) = rest
            .split_once('/')
            .ok_or_else(|| anyhow!("remote URL has no repository"))?;
        (format!("https://{host}"), p.to_string())
    } else if let Some(rest) = raw.strip_prefix("http://") {
        let (host, p) = rest
            .split_once('/')
            .ok_or_else(|| anyhow!("remote URL has no repository"))?;
        (format!("http://{host}"), p.to_string())
    } else if let Some((host, p)) = raw.split_once(':') {
        (format!("https://{host}"), p.to_string())
    } else {
        bail!("unsupported remote URL")
    };
    Ok((origin(&origin_url)?, path))
}

struct SyncLock {
    file: fs::File,
    path: PathBuf,
}

impl Drop for SyncLock {
    fn drop(&mut self) {
        // The lock is create-only so a crashed process leaves a visible marker. A
        // running process always removes its marker when the guard is dropped.
        let _ = self.file.sync_all();
        let _ = fs::remove_file(&self.path);
    }
}

fn lock(root: &Path) -> Result<SyncLock> {
    let git_dir = PathBuf::from(git(root, &["rev-parse", "--git-dir"])?);
    let path = if git_dir.is_absolute() {
        git_dir
    } else {
        root.join(git_dir)
    };
    let p = path.join("gfct-sync.lock");
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&p)
        .with_context(|| "another gfct sync is already running")?;
    Ok(SyncLock { file: f, path: p })
}
fn journal(root: &Path, text: &str) -> Result<()> {
    let gd = root.join(git(root, &["rev-parse", "--git-dir"])?);
    let d = if gd.is_absolute() { gd } else { root.join(gd) };
    let dir = d.join("gfct-sync");
    fs::create_dir_all(&dir)?;
    let p = dir.join("journal.json");
    let tmp = dir.join("journal.json.tmp");
    let mut f = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(tmp, p)?;
    Ok(())
}
fn operation_id(repo: &str, branch: &str, o: &str, l: &str, n: &str) -> String {
    let mut h = Sha256::new();
    h.update(repo.as_bytes());
    h.update([0]);
    h.update(branch.as_bytes());
    h.update([0]);
    h.update(o.as_bytes());
    h.update([0]);
    h.update(l.as_bytes());
    h.update([0]);
    h.update(n.as_bytes());
    hex(&h.finalize()[..16])
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn changed_paths(root: &Path, commit: &str) -> Result<Vec<String>> {
    let out = git(
        root,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            "-M",
            "-C",
            commit,
        ],
    )?;
    let paths = out
        .lines()
        .filter(|p| !p.is_empty())
        .map(|p| p.replace('\\', "/"))
        .collect::<Vec<_>>();
    if paths
        .iter()
        .any(|p| p.starts_with('/') || p.split('/').any(|x| x == ".."))
    {
        bail!("invalid path")
    }
    Ok(paths)
}

fn commit_metadata(root: &Path, commit: &str) -> Result<String> {
    git(
        root,
        &["show", "-s", "--format=%an%x00%ae%x00%aI%x00%B", commit],
    )
}

fn is_single_parent(root: &Path, commit: &str) -> bool {
    git(root, &["rev-list", "--parents", "-n", "1", commit])
        .map(|line| line.split_whitespace().count() == 2)
        .unwrap_or(false)
}
fn commits(root: &Path, old: &str, head: &str) -> Result<Vec<String>> {
    let out = git(
        root,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            &format!("{old}..{head}"),
        ],
    )?;
    let cs = out
        .lines()
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for c in &cs {
        let parents = git(root, &["rev-list", "--parents", "-n", "1", c])?;
        if parents.split_whitespace().count() != 2 {
            bail!("local merge cannot be replayed")
        }
    }
    Ok(cs)
}

fn replay_check(
    origin_name: &str,
    repo_path: &str,
    host: &Host,
    tip: &str,
    paths: &[String],
) -> Result<bool> {
    if paths.len() > 256
        || serde_json::to_vec(&serde_json::json!({"version":1,"tip":tip,"paths":paths}))?.len()
            > 64 * 1024
    {
        return Ok(false);
    }
    let token = host
        .id_token
        .as_deref()
        .ok_or_else(|| anyhow!("authentication unavailable"))?;
    let url = format!(
        "{}/{}/gitfacet/replay-check",
        origin_name.trim_end_matches('/'),
        repo_path.trim_start_matches('/')
    );
    let body = serde_json::json!({"version":1,"tip":tip,"paths":paths});
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let response = client
        .post(url)
        // GitFacet's authenticated Git routes use the same Basic envelope as the credential
        // helper. The token remains the password and is never included in diagnostics.
        .basic_auth("gitfacet", Some(token))
        .header("content-type", "application/json")
        .json(&body)
        .send();
    let response = match response {
        Ok(r) => r,
        Err(_) => bail!("gateway unavailable"),
    };
    if response.status().as_u16() == 503 || response.status().as_u16() == 429 {
        bail!("gateway temporarily unavailable")
    }
    if response.status().as_u16() == 401 || response.status().as_u16() == 403 {
        bail!("access unavailable")
    }
    if response.status().as_u16() == 409 {
        return Ok(false);
    }
    if !response.status().is_success() {
        bail!("gateway rejected replay check")
    }
    #[derive(serde::Deserialize)]
    struct Reply {
        eligible: bool,
    }
    Ok(response
        .json::<Reply>()
        .map(|r| r.eligible)
        .unwrap_or(false))
}

fn quarantine(
    root: &Path,
    id: &str,
    head: &str,
    old: &str,
    new: &str,
    commits: &[String],
    reason: &str,
) -> Result<String> {
    let r = format!("refs/gitfacet/quarantine/{id}");
    let current = oid(root, &r);
    if current.as_deref() != Some(head) {
        git(root, &["update-ref", &r, head, ""])?;
    }
    let gd = PathBuf::from(git(root, &["rev-parse", "--git-dir"])?);
    let gd = if gd.is_absolute() { gd } else { root.join(gd) };
    let dir = gd.join("gitfacet/quarantine");
    fs::create_dir_all(&dir)?;
    let m = serde_json::json!({"version":1,"old_remote":old,"new_remote":new,"commits":commits,"reason":reason});
    let p = dir.join(format!("{id}.json"));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&p)
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                OpenOptions::new().write(true).open(&p)
            } else {
                Err(e)
            }
        })?;
    f.write_all(serde_json::to_string(&m)?.as_bytes())?;
    f.sync_all()?;
    Ok(r)
}

pub fn run(args: SyncArgs) -> Result<std::process::ExitCode> {
    // JSON mode implies non-interactive behavior. The converse is deliberately
    // false so an operator can request quiet, human-readable status text.
    let json = args.json;
    let root = match repo_root() {
        Ok(r) => r,
        Err(_e) => {
            let o = result(1, "error", None, None, None, "not_a_repository");
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let status = git_output(&root, &["status", "--porcelain", "--untracked-files=all"]);
    if !status.stdout.is_empty() {
        let o = result(3, "dirty", None, None, None, "save_work");
        output(&o, json);
        return Ok(std::process::ExitCode::from(o.code()));
    }
    let _guard = match lock(&root) {
        Ok(f) => f,
        Err(_) => {
            let o = result(7, "retry_later", None, None, None, "lock_busy");
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let branch = match git(&root, &["symbolic-ref", "--short", "HEAD"]) {
        Ok(b) => b,
        Err(_) => {
            let o = result(1, "error", None, None, None, "attached_branch_required");
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let remote = git(&root, &["config", &format!("branch.{branch}.remote")]).unwrap_or_default();
    if remote != "origin" {
        let o = result(2, "unsupported", None, None, None, "origin_required");
        output(&o, json);
        return Ok(std::process::ExitCode::from(o.code()));
    }
    let merge_ref = git(&root, &["config", &format!("branch.{branch}.merge")]).unwrap_or_default();
    if !merge_ref.starts_with("refs/heads/") {
        let o = result(
            2,
            "unsupported",
            None,
            None,
            None,
            "tracking_branch_required",
        );
        output(&o, json);
        return Ok(std::process::ExitCode::from(o.code()));
    }
    let track = format!(
        "refs/remotes/origin/{}",
        merge_ref.trim_start_matches("refs/heads/")
    );
    let l = match oid(&root, "HEAD") {
        Some(x) => x,
        None => {
            let o = result(1, "error", None, None, None, "head_unavailable");
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let old_tip = match oid(&root, &track) {
        Some(x) => x,
        None => {
            let o = result(
                5,
                "base_unknown",
                None,
                None,
                None,
                "tracking_tip_unavailable",
            );
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let remote_url =
        match git(&root, &["remote", "get-url", "origin"]).and_then(|u| remote_origin(&u)) {
            Ok(v) => v,
            Err(_) => {
                let o = result(2, "unsupported", None, None, None, "unsupported_server");
                output(&o, json);
                return Ok(std::process::ExitCode::from(o.code()));
            }
        };
    let host = match select_host(&remote_url.0) {
        Ok(h) => h,
        Err(_) => {
            // Do not report the tracking OID before caller authentication and
            // profile binding have succeeded.
            let o = result(
                6,
                "access_unavailable",
                None,
                None,
                None,
                "profile_unavailable",
            );
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let before_reflog = git(&root, &["reflog", "show", "--format=%H", &track]).unwrap_or_default();
    let _ = journal(
        &root,
        &serde_json::json!({"phase":"before_fetch","head":l,"tracking":old_tip,"branch":branch})
            .to_string(),
    );
    let fetched = git_output(
        &root,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "fetch",
            "--no-write-fetch-head",
            "--no-tags",
            "--no-prune",
            "origin",
            &format!("{merge_ref}:{track}"),
        ],
    );
    if !fetched.status.success() {
        let o = result(7, "retry_later", None, Some(old_tip), None, "fetch_failed");
        output(&o, json);
        return Ok(std::process::ExitCode::from(o.code()));
    }
    let n = match oid(&root, &track) {
        Some(x) => x,
        None => {
            let o = result(
                5,
                "base_unknown",
                None,
                Some(old_tip),
                None,
                "new_tip_unavailable",
            );
            output(&o, json);
            return Ok(std::process::ExitCode::from(o.code()));
        }
    };
    let mut old = old_tip.clone();
    let mut transition = "unchanged";
    // A forced update can be followed by a manual fast-forward of the tracking
    // ref before sync starts. In that case the current tracking tip equals N,
    // while an older reflog entry is the only evidence of the retired line.
    if old == n && l != n {
        for candidate in before_reflog.lines().skip(1).filter(|x| x.len() == 40) {
            if is_ancestor(&root, candidate, &l) && !is_ancestor(&root, candidate, &n) {
                old = candidate.to_string();
                transition = "rewrite";
                break;
            }
        }
    }
    if old != n {
        transition = if is_ancestor(&root, &old, &n) {
            "fast_forward"
        } else {
            "rewrite"
        };
        if transition == "fast_forward" {
            for candidate in before_reflog.lines().filter(|x| x.len() == 40) {
                if is_ancestor(&root, candidate, &l) && !is_ancestor(&root, candidate, &n) {
                    old = candidate.to_string();
                    transition = "rewrite";
                    break;
                }
            }
        }
    }
    let id = operation_id(&root.to_string_lossy(), &branch, &old, &l, &n);
    let mut out = result(
        0,
        "unchanged",
        Some(transition),
        Some(old.clone()),
        Some(n.clone()),
        "none",
    );
    let cs = if old == l {
        Vec::new()
    } else if is_ancestor(&root, &old, &l) {
        match commits(&root, &old, &l) {
            Ok(v) => v,
            Err(_) => {
                let q = quarantine(&root, &id, &l, &old, &n, &[], "unsupported_local_history")
                    .unwrap_or_default();
                out.exit = 4;
                out.status = "quarantined";
                out.action = "review_local";
                out.quarantine_ref = Some(q);
                output(&out, json);
                return Ok(std::process::ExitCode::from(out.code()));
            }
        }
    } else {
        let q = quarantine(&root, &id, &l, &old, &n, &[], "base_unknown").unwrap_or_default();
        out.exit = 5;
        out.status = "base_unknown";
        out.action = "review_local";
        out.quarantine_ref = Some(q);
        output(&out, json);
        return Ok(std::process::ExitCode::from(out.code()));
    };
    if !cs.is_empty() {
        let mut paths = Vec::new();
        for c in &cs {
            match changed_paths(&root, c) {
                Ok(ps) if ps.is_empty() => {
                    let q = quarantine(&root, &id, &l, &old, &n, &cs, "empty_commit")
                        .unwrap_or_default();
                    out.exit = 4;
                    out.status = "quarantined";
                    out.action = "review_local";
                    out.quarantine_ref = Some(q);
                    output(&out, json);
                    return Ok(std::process::ExitCode::from(out.code()));
                }
                Ok(ps) => paths.extend(ps),
                Err(_) => {
                    let q = quarantine(&root, &id, &l, &old, &n, &cs, "invalid_paths")
                        .unwrap_or_default();
                    out.exit = 4;
                    out.status = "quarantined";
                    out.action = "review_local";
                    out.quarantine_ref = Some(q);
                    output(&out, json);
                    return Ok(std::process::ExitCode::from(out.code()));
                }
            }
        }
        paths.sort();
        paths.dedup();
        match replay_check(&remote_url.0, &remote_url.1, &host, &n, &paths) {
            Ok(true) => {}
            Ok(false) => {
                let q = quarantine(&root, &id, &l, &old, &n, &cs, "replay_not_eligible")
                    .unwrap_or_default();
                out.exit = 4;
                out.status = "quarantined";
                out.action = "review_local";
                out.quarantine_ref = Some(q);
                output(&out, json);
                return Ok(std::process::ExitCode::from(out.code()));
            }
            Err(_) => {
                out.exit = 7;
                out.status = "retry_later";
                out.action = "gateway_unavailable";
                output(&out, json);
                return Ok(std::process::ExitCode::from(out.code()));
            }
        }
        let backup = format!("refs/gitfacet/backup/{id}");
        let _ = git(&root, &["update-ref", &backup, &l]);
        let tmp = std::env::temp_dir().join(format!("gfct-rebase-{id}"));
        let _ = fs::remove_dir_all(&tmp);
        if !git_status(
            &root,
            &["worktree", "add", "--detach", tmp.to_str().unwrap(), &n],
        ) {
            let q = quarantine(&root, &id, &l, &old, &n, &cs, "worktree_unavailable")
                .unwrap_or_default();
            out.exit = 4;
            out.status = "quarantined";
            out.action = "review_local";
            out.quarantine_ref = Some(q);
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        let reb = git_output(
            &tmp,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "rebase.autoStash=false",
                "-c",
                "rebase.autoSquash=false",
                "rebase",
                "--reapply-cherry-picks",
                "--empty=keep",
                "--onto",
                &n,
                &old,
                &l,
            ],
        );
        let candidate = oid(&tmp, "HEAD");
        let _ = git(
            &root,
            &["worktree", "remove", "--force", tmp.to_str().unwrap()],
        );
        let _ = fs::remove_dir_all(&tmp);
        if !reb.status.success() || candidate.is_none() {
            let q =
                quarantine(&root, &id, &l, &old, &n, &cs, "replay_conflict").unwrap_or_default();
            out.exit = 4;
            out.status = "quarantined";
            out.action = "review_local";
            out.quarantine_ref = Some(q);
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        let candidate = candidate.unwrap();
        let replayed_commits_output = git(
            &tmp,
            &["rev-list", "--reverse", &format!("{n}..{candidate}")],
        )
        .unwrap_or_default();
        let replayed_commits = replayed_commits_output
            .lines()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>();
        if replayed_commits.len() != cs.len()
            || replayed_commits.iter().any(|commit| {
                changed_paths(&tmp, commit)
                    .map(|paths| paths.is_empty())
                    .unwrap_or(true)
            })
            || replayed_commits
                .iter()
                .zip(cs.iter())
                .any(|(new_commit, original)| {
                    !is_single_parent(&tmp, new_commit)
                        || commit_metadata(&tmp, new_commit).ok()
                            != commit_metadata(&root, original).ok()
                })
        {
            let q = quarantine(&root, &id, &l, &old, &n, &cs, "empty_replay").unwrap_or_default();
            out.exit = 4;
            out.status = "quarantined";
            out.action = "review_local";
            out.quarantine_ref = Some(q);
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        let _ = journal(
            &root,
            &serde_json::json!({"phase":"install","old_head":l,"candidate":candidate}).to_string(),
        );
        if !git_status(
            &root,
            &[
                "update-ref",
                &format!("refs/heads/{branch}"),
                &candidate,
                &l,
            ],
        ) {
            out.exit = 7;
            out.status = "retry_later";
            out.action = "ref_changed";
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        if !git_status(&root, &["reset", "--hard", &candidate]) {
            out.exit = 8;
            out.status = "recovery_required";
            out.action = "recover_checkout";
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        out.status = "rebased";
        out.action = "none";
        out.replayed = cs.len() as u32;
    } else if old != n {
        if !git_status(
            &root,
            &["update-ref", &format!("refs/heads/{branch}"), &n, &l],
        ) {
            out.exit = 7;
            out.status = "retry_later";
            out.action = "ref_changed";
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        if !git_status(&root, &["reset", "--hard", &n]) {
            out.exit = 8;
            out.status = "recovery_required";
            out.action = "recover_checkout";
            output(&out, json);
            return Ok(std::process::ExitCode::from(out.code()));
        }
        out.status = if transition == "fast_forward" {
            "fast_forwarded"
        } else {
            "realigned"
        };
        out.action = "none";
    } else if !cs.is_empty() {
        out.status = "ahead";
    }
    if args.purge_local {
        if out.exit != 0
            || root
                .join(".git")
                .join("gitfacet")
                .join("quarantine")
                .exists()
        {
            out.exit = 9;
            out.status = "purge_incomplete";
            out.purge = "skipped";
            out.action = "purge_guard";
        } else if git_status(
            &root,
            &[
                "reflog",
                "expire",
                "--expire=now",
                "--expire-unreachable=now",
                "--all",
            ],
        ) && git_status(&root, &["gc", "--prune=now"])
        {
            out.purge = "completed";
        } else {
            out.exit = 9;
            out.status = "purge_incomplete";
            out.purge = "failed";
            out.action = "purge_failed";
        }
    }
    output(&out, json);
    Ok(std::process::ExitCode::from(out.code()))
}
