//! Local bare reference repositories used by the gateway.
//!
//! The repository is deliberately a small, private implementation detail. It contains only the
//! upstream branch and is never exposed as a client-facing Git endpoint. Credentials are supplied
//! to Git through its environment and are never included in command arguments or logs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use gitacl_core::{gitcmd, private_dir, Secret, TenantContext};
use tokio::process::Command;
use tokio::sync::{Mutex, Notify};

pub const DEFAULT_HEAD_CHECK_SECS: u64 = 3;
pub const DEFAULT_READY_CHECK_SECS: u64 = 10;
pub const DEFAULT_RULES_FAIL_SECS: u64 = 15;

/// Resolve the root holding per-tenant bare repositories.
pub fn reference_root(get: impl Fn(&str) -> Option<String>, state_dir: &Path) -> PathBuf {
    get("GITACL_REFERENCE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| state_dir.join("reference"))
}

/// Validated timeouts for the reference repository subsystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceConfig {
    pub head_check: Duration,
    pub ready_check: Duration,
    pub rules_fail: Duration,
}

impl Default for ReferenceConfig {
    fn default() -> Self {
        Self {
            head_check: Duration::from_secs(DEFAULT_HEAD_CHECK_SECS),
            ready_check: Duration::from_secs(DEFAULT_READY_CHECK_SECS),
            rules_fail: Duration::from_secs(DEFAULT_RULES_FAIL_SECS),
        }
    }
}

impl ReferenceConfig {
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        fn seconds(
            get: &impl Fn(&str) -> Option<String>,
            name: &str,
            default: u64,
        ) -> Result<Duration> {
            match get(name).filter(|v| !v.is_empty()) {
                None => Ok(Duration::from_secs(default)),
                Some(v) => v
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .map(Duration::from_secs)
                    .with_context(|| format!("invalid {name}: positive seconds expected")),
            }
        }
        Ok(Self {
            head_check: seconds(&get, "GITACL_HEAD_CHECK_SECS", DEFAULT_HEAD_CHECK_SECS)?,
            ready_check: seconds(&get, "GITACL_READY_CHECK_SECS", DEFAULT_READY_CHECK_SECS)?,
            rules_fail: seconds(&get, "GITACL_RULES_FAIL_SECS", DEFAULT_RULES_FAIL_SECS)?,
        })
    }
}

/// Result of a synchronization. Only aggregate values are retained for structured logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncReport {
    pub before: Option<[u8; 20]>,
    pub after: [u8; 20],
    pub bytes: u64,
    pub duration: Duration,
    pub changed: bool,
}

impl SyncReport {
    pub fn log(&self, cause: &'static str) {
        let before = self.before.map(hex_oid);
        let after = hex_oid(self.after);
        tracing::info!(
            cause,
            before = before.as_deref().unwrap_or("none"),
            after,
            changed = self.changed,
            bytes = self.bytes,
            duration_ms = self.duration.as_millis() as u64,
            "reference repository synchronized"
        );
    }
}

/// A private bare repository for one served tenant.
pub struct ReferenceRepository {
    root: PathBuf,
    tenant: TenantContext,
    path: PathBuf,
    config: ReferenceConfig,
    write_lock: Arc<Mutex<()>>,
    head: Mutex<Option<String>>,
}

impl std::fmt::Debug for ReferenceRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReferenceRepository")
            .field("tenant", &self.tenant.id)
            .finish()
    }
}

impl ReferenceRepository {
    pub fn new(root: PathBuf, tenant: TenantContext) -> Result<Self> {
        Self::with_config(root, tenant, ReferenceConfig::default())
    }

    pub fn with_config(
        root: PathBuf,
        tenant: TenantContext,
        config: ReferenceConfig,
    ) -> Result<Self> {
        if !gitacl_core::valid_tenant_id(&tenant.id) {
            bail!("invalid tenant identifier")
        }
        if tenant.repo.is_empty()
            || tenant
                .repo
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == "..")
        {
            bail!("invalid repository identifier")
        }
        // The tenant ID is the only directory component. Repository names are retained in the
        // tenant's own namespace, preventing alternates or cross-tenant path traversal.
        let path = root.join(format!("{}.git", tenant.id));
        Ok(Self {
            root,
            tenant,
            path,
            config,
            write_lock: Arc::new(Mutex::new(())),
            head: Mutex::new(None),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn tenant(&self) -> &TenantContext {
        &self.tenant
    }
    pub fn config(&self) -> ReferenceConfig {
        self.config
    }

    pub fn head_check_timeout(&self) -> Duration {
        self.config.head_check
    }

    /// Create or strictly synchronize the local branch from the upstream repository.
    pub async fn synchronize(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        cause: &'static str,
    ) -> Result<SyncReport> {
        let _guard = self.write_lock.lock().await;
        private_dir(&self.root)?;
        let start = Instant::now();
        let before = self.read_head().await.ok().and_then(|s| parse_oid(&s));
        if !self.path.join("HEAD").exists() {
            run(self.git(None).args(["init", "--bare", "-q"])).await?;
        }
        private_dir(&self.path)?;
        // A bare repository with an invalid HEAD is rebuilt. This also prevents stale refs from
        // surviving a damaged volume. Only refs/heads/<branch> is retained.
        let valid = self.read_head().await.is_ok();
        if !valid {
            let _ = tokio::fs::remove_dir_all(&self.path).await;
            private_dir(&self.root)?;
            run(self.git(None).args(["init", "--bare", "-q"])).await?;
        }
        let auth = authorization.map(Secret::new);
        let remote_head = self.remote_head(remote_url, auth.as_ref()).await?;
        if before == parse_oid(&remote_head) {
            let after = parse_oid(&remote_head).context("invalid upstream head")?;
            let report = SyncReport {
                before,
                after,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            *self.head.lock().await = Some(remote_head);
            report.log(cause);
            return Ok(report);
        }
        let mut cmd = self.git(auth.as_ref());
        cmd.args([
            "fetch",
            "--prune",
            "--no-tags",
            "--quiet",
            remote_url,
            &format!(
                "+refs/heads/{}:refs/heads/{}",
                self.tenant.branch, self.tenant.branch
            ),
        ]);
        run(&mut cmd)
            .await
            .map_err(|_| anyhow::anyhow!("reference synchronization failed"))?;
        // Delete every local branch except the served branch. This makes upstream authoritative
        // after rewinds and protects against refs left by an interrupted write.
        let refs = run(self
            .git(None)
            .args(["for-each-ref", "--format=%(refname)", "refs/heads"]))
        .await
        .unwrap_or_default();
        for r in String::from_utf8_lossy(&refs).lines() {
            if r != format!("refs/heads/{}", self.tenant.branch) {
                let _ = run(self.git(None).args(["update-ref", "-d", r])).await;
            }
        }
        let after_s = self.read_head().await?;
        let after = parse_oid(&after_s).context("invalid synchronized head")?;
        let changed = before != Some(after);
        let report = SyncReport {
            before,
            after,
            bytes: 0,
            duration: start.elapsed(),
            changed,
        };
        *self.head.lock().await = Some(after_s);
        report.log(cause);
        Ok(report)
    }

    async fn remote_head(&self, remote_url: &str, auth: Option<&Secret>) -> Result<String> {
        let mut cmd = self.git(auth);
        cmd.env("GIT_PROTOCOL", "version=2");
        let out = run(cmd.args([
            "ls-remote",
            "--refs",
            remote_url,
            &format!("refs/heads/{}", self.tenant.branch),
        ]))
        .await
        .context("checking upstream head")?;
        let line = String::from_utf8(out)?;
        let (oid, reference) = line
            .lines()
            .next()
            .and_then(|line| line.split_once('\t'))
            .context("upstream branch is missing")?;
        if reference != format!("refs/heads/{}", self.tenant.branch) {
            bail!("upstream returned an unexpected branch")
        }
        if parse_oid(oid).is_none() {
            bail!("upstream returned an invalid head")
        }
        Ok(oid.to_string())
    }

    pub async fn read_head(&self) -> Result<String> {
        let out = run(self
            .git(None)
            .args(["rev-parse", &format!("refs/heads/{}", self.tenant.branch)]))
        .await?;
        let value = String::from_utf8(out)?.trim().to_string();
        if parse_oid(&value).is_none() {
            bail!("reference head is invalid")
        }
        Ok(value)
    }

    pub async fn cached_head(&self) -> Option<String> {
        self.head.lock().await.clone()
    }

    pub async fn all_paths_at(&self, head: &str) -> Result<Vec<String>> {
        validate_oid(head)?;
        let out = run(self.git(None).args(["ls-tree", "-r", "--name-only", head])).await?;
        Ok(String::from_utf8(out)?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Read every `.permissions` file and every path under `.org/` at a commit.
    pub async fn permission_files_at(&self, head: &str) -> Result<Vec<(String, String)>> {
        validate_oid(head)?;
        let out = run(self
            .git(None)
            .args(["ls-tree", "-r", "-z", "--full-tree", head]))
        .await?;
        let mut files = Vec::new();
        for entry in String::from_utf8(out)?
            .split('\0')
            .filter(|e| !e.is_empty())
        {
            let (meta, path) = entry.split_once('\t').context("invalid tree entry")?;
            let mut fields = meta.split_whitespace();
            let _mode = fields.next();
            let kind = fields.next();
            let oid = fields.next().context("missing object id")?;
            if kind != Some("blob")
                || !(path.ends_with(".permissions") || path == ".org" || path.starts_with(".org/"))
            {
                continue;
            }
            let body = run(self.git(None).args(["cat-file", "blob", oid])).await?;
            files.push((path.to_string(), String::from_utf8(body)?));
        }
        Ok(files)
    }

    pub async fn first_parent_history(
        &self,
        head: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<String>)>> {
        validate_oid(head)?;
        let out = run(self.git(None).args([
            "rev-list",
            "--first-parent",
            &format!("--max-count={limit}"),
            head,
        ]))
        .await?;
        let mut result = Vec::new();
        for commit in String::from_utf8(out)?.lines() {
            let parents = String::from_utf8(
                run(self
                    .git(None)
                    .args(["rev-list", "--parents", "-n", "1", commit]))
                .await?,
            )?;
            let mut fields = parents.split_whitespace();
            let _ = fields.next();
            result.push((commit.to_string(), fields.map(str::to_string).collect()));
        }
        Ok(result)
    }

    fn git(&self, auth: Option<&Secret>) -> Command {
        gitcmd::git_command(&self.path, auth)
    }
}

fn validate_oid(value: &str) -> Result<()> {
    if parse_oid(value).is_none() {
        bail!("invalid commit id")
    }
    Ok(())
}
fn hex_oid(value: [u8; 20]) -> String {
    value.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_oid(value: &str) -> Option<[u8; 20]> {
    let value = value.trim();
    if value.len() != 40 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 20];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}
async fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    gitcmd::run(cmd, gitcmd::Input::None).await
}

#[derive(Default)]
struct CheckState {
    running: bool,
    generation: u64,
    last: Option<(u64, Result<String, String>)>,
}

/// Shared one-flight head checks. A caller arriving while a check runs waits for that check. A
/// caller arriving after it completed starts the next check, so no request uses a check that
/// started before its arrival.
pub struct SharedHeadChecker {
    state: Mutex<CheckState>,
    done: Notify,
}
impl Default for SharedHeadChecker {
    fn default() -> Self {
        Self {
            state: Mutex::new(CheckState::default()),
            done: Notify::new(),
        }
    }
}
impl SharedHeadChecker {
    pub async fn check<F, Fut>(&self, timeout: Duration, operation: F) -> Result<String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<String>>,
    {
        let (generation, waiter) = {
            let mut state = self.state.lock().await;
            if state.running {
                (state.generation, true)
            } else {
                state.running = true;
                state.generation += 1;
                (state.generation, false)
            }
        };
        if waiter {
            loop {
                let notified = self.done.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let state = self.state.lock().await;
                if !state.running && state.last.as_ref().is_some_and(|(g, _)| *g == generation) {
                    return state
                        .last
                        .as_ref()
                        .unwrap()
                        .1
                        .clone()
                        .map_err(anyhow::Error::msg);
                }
                drop(state);
                notified.await;
            }
        }
        let result = tokio::time::timeout(timeout, operation())
            .await
            .map_err(|_| anyhow::anyhow!("upstream head check timed out"))
            .and_then(|r| r);
        let public = result.as_ref().map(Clone::clone).map_err(|e| e.to_string());
        let mut state = self.state.lock().await;
        state.last = Some((generation, public));
        state.running = false;
        drop(state);
        self.done.notify_waiters();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_root() {
        let state = Path::new("/tmp/state");
        assert_eq!(reference_root(|_| None, state), state.join("reference"));
        assert_eq!(
            reference_root(
                |n| (n == "GITACL_REFERENCE_DIR").then(|| "/cache/reference".into()),
                state
            ),
            PathBuf::from("/cache/reference")
        );
        assert_eq!(
            ReferenceConfig::default().head_check,
            Duration::from_secs(3)
        );
    }
    #[tokio::test]
    async fn shared_check_has_one_operation() {
        let checker = Arc::new(SharedHeadChecker::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = checker.clone();
            let n = calls.clone();
            tasks.push(tokio::spawn(async move {
                c.check(Duration::from_secs(1), || async move {
                    n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    Ok("a".into())
                })
                .await
                .unwrap()
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), "a");
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
