//! Local bare reference repositories used by the gateway.
//!
//! The repository is deliberately a small, private implementation detail. It contains only the
//! upstream branch and is never exposed as a client-facing Git endpoint. Credentials are supplied
//! to Git through its environment and are never included in command arguments or logs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use gitacl_core::{gitcmd, private_dir, Secret, TenantContext, UpstreamDenied};
use reqwest::{Client, StatusCode};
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

/// Resolve and validate the upstream base URL. The repository path is appended by the caller.
pub fn upstream_base(get: impl Fn(&str) -> Option<String>) -> Result<String> {
    let base = get("GITACL_UPSTREAM_URL")
        .or_else(|| get("JOSH_REMOTE"))
        .unwrap_or_else(|| "https://github.com".to_string());
    let base = base.trim().trim_end_matches('/').to_string();
    if !(base.starts_with("http://") || base.starts_with("https://"))
        || base.contains('\n')
        || base.contains('\r')
        || base.contains('\0')
    {
        bail!("invalid upstream URL")
    }
    Ok(base)
}

pub fn upstream_repo_url(
    get: impl Fn(&str) -> Option<String>,
    tenant: &TenantContext,
) -> Result<String> {
    let base = upstream_base(get)?;
    if tenant.repo.is_empty() || tenant.repo.split('/').any(|p| !valid_repo_segment(p)) {
        bail!("invalid repository identifier")
    }
    Ok(format!("{base}/{}.git", tenant.repo))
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
    http: Client,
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
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("building upstream HTTP client")?;
        Self::with_http(root, tenant, config, http)
    }

    pub fn with_http(
        root: PathBuf,
        tenant: TenantContext,
        config: ReferenceConfig,
        http: Client,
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
        // Every tenant owns a private namespace and every repository segment is validated before
        // it becomes a path component. This prevents collisions between repositories in one
        // workspace and prevents alternates from crossing tenant boundaries.
        let mut path = root.join(&tenant.id);
        for segment in tenant
            .repo
            .split('/')
            .take(tenant.repo.split('/').count().saturating_sub(1))
        {
            if !valid_repo_segment(segment) {
                bail!("invalid repository identifier")
            }
            path.push(segment);
        }
        let last = tenant.repo.rsplit('/').next().unwrap();
        if !valid_repo_segment(last) {
            bail!("invalid repository identifier")
        }
        path.push(format!("{last}.git"));
        Ok(Self {
            root,
            tenant,
            path,
            config,
            write_lock: Arc::new(Mutex::new(())),
            head: Mutex::new(None),
            http,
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
        let mut parent = self.path.parent().context("reference path has no parent")?;
        let mut ancestors = Vec::new();
        while parent != self.root.as_path() {
            ancestors.push(parent);
            parent = parent.parent().context("reference path escaped root")?;
        }
        for directory in ancestors.into_iter().rev() {
            private_dir(directory)?;
        }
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
        if let Some(before_oid) = before {
            if let Some(after_oid) = parse_oid(&remote_head) {
                let before_text = hex_oid(before_oid);
                let after_text = hex_oid(after_oid);
                let ancestor = run(self.git(None).args([
                    "merge-base",
                    "--is-ancestor",
                    &before_text,
                    &after_text,
                ]))
                .await
                .is_ok();
                if !ancestor && before_oid != after_oid {
                    tracing::warn!("ALERT upstream rewind detected for reference repository");
                }
            }
        }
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
        if remote_url.starts_with("http://") || remote_url.starts_with("https://") {
            match self.http_ls_refs(remote_url, auth).await {
                Ok(head) => return Ok(head),
                Err(error) if error.downcast_ref::<UpstreamDenied>().is_some() => {
                    return Err(error)
                }
                Err(error) if error.to_string().contains("timed out") => return Err(error),
                Err(_) => {
                    // GitHub and older Git servers may reject a v2 POST. Retry the standard
                    // upload-pack advertisement over GET before falling back to Git's transport.
                    match self.http_info_refs(remote_url, auth).await {
                        Ok(head) => return Ok(head),
                        Err(error) if error.downcast_ref::<UpstreamDenied>().is_some() => {
                            return Err(error)
                        }
                        Err(error) if error.to_string().contains("timed out") => return Err(error),
                        Err(_) => {}
                    }
                }
            }
        }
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

    async fn http_ls_refs(&self, remote_url: &str, auth: Option<&Secret>) -> Result<String> {
        let mut body = Vec::new();
        body.extend(pkt_line(b"version=2\n"));
        body.extend(pkt_line(b"command=ls-refs\n"));
        body.extend(pkt_line(b"peel\n"));
        body.extend(pkt_line(b"symrefs\n"));
        body.extend(pkt_line(
            format!("ref-prefix refs/heads/{}\n", self.tenant.branch).as_bytes(),
        ));
        body.extend_from_slice(b"0000");
        let endpoint = format!("{}/git-upload-pack", remote_url.trim_end_matches('/'));
        let mut request = self
            .http
            .post(endpoint)
            .header("Git-Protocol", "version=2")
            .header("Content-Type", "application/x-git-upload-pack-request")
            .header("Accept", "application/x-git-upload-pack-result")
            .body(body);
        if let Some(auth) = auth {
            request = request.header("Authorization", auth.expose().to_string());
        }
        let (status, body) = tokio::time::timeout(self.config.head_check, async {
            let response = request
                .send()
                .await
                .context("upstream ls-refs unavailable")?;
            let status = response.status();
            let body = response
                .bytes()
                .await
                .context("upstream ls-refs response unavailable")?;
            Ok::<_, anyhow::Error>((status, body))
        })
        .await
        .map_err(|_| anyhow::anyhow!("upstream ls-refs timed out"))??;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(anyhow::Error::new(UpstreamDenied(status.as_u16())));
        }
        if !status.is_success() {
            bail!("upstream ls-refs returned an unsuccessful status")
        }
        parse_advertised_head(&body, &self.tenant.branch)
    }

    async fn http_info_refs(&self, remote_url: &str, auth: Option<&Secret>) -> Result<String> {
        let mut request = self
            .http
            .get(format!("{remote_url}/info/refs?service=git-upload-pack"))
            .header("Accept", "application/x-git-upload-pack-advertisement");
        if let Some(auth) = auth {
            request = request.header("Authorization", auth.expose().to_string());
        }
        let (status, body) = tokio::time::timeout(self.config.head_check, async {
            let response = request
                .send()
                .await
                .context("upstream advertisement unavailable")?;
            let status = response.status();
            let body = response
                .bytes()
                .await
                .context("upstream advertisement response unavailable")?;
            Ok::<_, anyhow::Error>((status, body))
        })
        .await
        .map_err(|_| anyhow::anyhow!("upstream advertisement timed out"))??;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(anyhow::Error::new(UpstreamDenied(status.as_u16())));
        }
        if !status.is_success() {
            bail!("upstream advertisement returned an unsuccessful status")
        }
        parse_advertised_head(&body, &self.tenant.branch)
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

    /// Compact the private object database and discard unreachable objects older than one hour.
    /// Callers schedule this operation out of band. It takes the same write lock as a sync so a
    /// maintenance run can never observe or publish a partially updated branch.
    pub async fn maintain(&self) -> Result<()> {
        let _guard = self.write_lock.lock().await;
        if !self.path.join("HEAD").exists() {
            return Ok(());
        }
        run(self
            .git(None)
            .args(["reflog", "expire", "--expire=1.hour.ago", "--all"]))
        .await?;
        run(self.git(None).args(["repack", "-Ad"])).await?;
        run(self.git(None).args(["prune", "--expire=1.hour.ago"])).await?;
        Ok(())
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
            .args(["ls-tree", "-r", "-z", "-l", "--full-tree", head]))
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
            let size = fields
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(u64::MAX);
            if kind != Some("blob")
                || !(path.ends_with(".permissions") || path == ".org" || path.starts_with(".org/"))
            {
                continue;
            }
            if size > acl::push_policy::MAX_RIGHTS_FILE_BYTES {
                bail!("permission file exceeds the configured size limit")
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

fn pkt_line(value: &[u8]) -> Vec<u8> {
    let length = value.len() + 4;
    let mut line = format!("{length:04x}").into_bytes();
    line.extend_from_slice(value);
    line
}

fn parse_advertised_head(body: &[u8], branch: &str) -> Result<String> {
    let wanted = format!("refs/heads/{branch}");
    let text = String::from_utf8_lossy(body);
    for line in text.split('\n') {
        let line = line.trim_matches('\0').trim();
        let line = line.get(4..).unwrap_or(line);
        let mut fields = line.split_whitespace();
        let Some(oid) = fields.next() else { continue };
        let Some(reference) = fields.next() else {
            continue;
        };
        if reference == wanted && parse_oid(oid).is_some() {
            return Ok(oid.to_string());
        }
    }
    bail!("upstream branch is missing")
}

fn validate_oid(value: &str) -> Result<()> {
    if parse_oid(value).is_none() {
        bail!("invalid commit id")
    }
    Ok(())
}
fn valid_repo_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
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

/// Shared head checks. Calls arriving during generation `g` wait for `g`, then share exactly one
/// successor check when `g` succeeds. A failed generation is propagated to every waiter without a
/// retry stampede.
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
        F: Fn() -> Fut + Clone,
        Fut: std::future::Future<Output = Result<String>>,
    {
        let (arrival_generation, run_now) = {
            let mut state = self.state.lock().await;
            if state.running {
                (state.generation, false)
            } else {
                state.running = true;
                state.generation += 1;
                (state.generation, true)
            }
        };
        if run_now {
            return self.run_generation(timeout, operation).await;
        }
        loop {
            let notified = self.done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let mut state = self.state.lock().await;
            if state.running {
                drop(state);
                notified.await;
                continue;
            }
            if let Some((generation, result)) = &state.last {
                if *generation > arrival_generation {
                    return result.clone().map_err(anyhow::Error::msg);
                }
                if *generation == arrival_generation {
                    if let Err(error) = result {
                        return Err(anyhow::anyhow!(error.clone()));
                    }
                    // This waiter is the sole caller that starts the successor. Other waiters
                    // observe `running=true` and join this generation.
                    state.running = true;
                    state.generation += 1;
                    drop(state);
                    return self.run_generation(timeout, operation).await;
                }
            }
            drop(state);
            notified.await;
        }
    }

    async fn run_generation<F, Fut>(&self, timeout: Duration, operation: F) -> Result<String>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<String>>,
    {
        let result = tokio::time::timeout(timeout, operation())
            .await
            .map_err(|_| anyhow::anyhow!("upstream head check timed out"))
            .and_then(|result| result);
        let public = result
            .as_ref()
            .map(Clone::clone)
            .map_err(|error| error.to_string());
        let mut state = self.state.lock().await;
        state.last = Some((state.generation, public));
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

    #[test]
    fn upstream_url_resolution_rejects_non_http_and_trims() {
        let tenant = TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        };
        assert_eq!(
            upstream_repo_url(
                |name| (name == "GITACL_UPSTREAM_URL").then(|| " https://git.example/ ".into()),
                &tenant
            )
            .unwrap(),
            "https://git.example/org/repo.git"
        );
        assert!(upstream_base(|_| Some("file:///tmp/repo".into())).is_err());
        assert!(upstream_base(|_| Some("ext::ssh host/repo".into())).is_err());
    }

    #[test]
    fn repository_path_isolated_by_tenant_and_repository() {
        let root = PathBuf::from("/cache/reference");
        let a = ReferenceRepository::new(
            root.clone(),
            TenantContext {
                id: "tenant-a".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let b = ReferenceRepository::new(
            root,
            TenantContext {
                id: "tenant-b".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        assert_eq!(
            a.path(),
            Path::new("/cache/reference/tenant-a/org/repo.git")
        );
        assert_ne!(a.path(), b.path());
    }
    #[tokio::test]
    async fn shared_check_starts_one_successor_for_waiters() {
        let checker = Arc::new(SharedHeadChecker::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = checker.clone();
            let n = calls.clone();
            tasks.push(tokio::spawn(async move {
                c.check(Duration::from_secs(1), || {
                    let n = n.clone();
                    async move {
                        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        Ok(format!("g{}", n.load(std::sync::atomic::Ordering::SeqCst)))
                    }
                })
                .await
                .unwrap()
            }));
        }
        let mut results = Vec::new();
        for task in tasks {
            results.push(task.await);
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(results.len(), 8);
        assert_eq!(
            results
                .iter()
                .filter(|r| r.as_ref().unwrap() == "g1")
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| r.as_ref().unwrap() == "g2")
                .count(),
            7
        );
    }

    #[tokio::test]
    async fn failed_generation_is_shared_without_retry_stampede() {
        let checker = Arc::new(SharedHeadChecker::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = checker.clone();
            let n = calls.clone();
            tasks.push(tokio::spawn(async move {
                c.check(Duration::from_secs(1), || {
                    let n = n.clone();
                    async move {
                        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        Err(anyhow::anyhow!("upstream unavailable"))
                    }
                })
                .await
            }));
        }
        for task in tasks {
            assert!(task.await.unwrap().is_err());
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
