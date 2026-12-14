//! Local bare reference repositories used by the gateway.
//!
//! The repository is deliberately a small, private implementation detail. It contains only the
//! upstream branch and is never exposed as a client-facing Git endpoint. Credentials are supplied
//! to Git through its environment and are never included in command arguments or logs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use gitacl_core::{gitcmd, private_dir, Bounded, Secret, TenantContext, UpstreamDenied};
use reqwest::{Client, StatusCode};
use ring::digest::{digest, SHA256};
use tokio::process::Command;
use tokio::sync::{Mutex, Notify};

pub const DEFAULT_HEAD_CHECK_SECS: u64 = 3;
pub const DEFAULT_READY_CHECK_SECS: u64 = 10;
pub const DEFAULT_RULES_FAIL_SECS: u64 = 15;
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60 * 60);
const PATH_CACHE_ENTRIES: usize = 2;
const MAX_CACHED_PATHS_BYTES: usize = 32 * 1024 * 1024;
const PERMISSION_FILE_CACHE_ENTRIES: usize = 32;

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
    paths: Mutex<Bounded<String, Arc<Vec<String>>>>,
    permission_digests: Mutex<Bounded<String, String>>,
    permission_files: Mutex<Bounded<String, Vec<(String, String)>>>,
    last_maintenance: Mutex<Instant>,
    maintenance_running: AtomicBool,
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
            paths: Mutex::new(Bounded::new(PATH_CACHE_ENTRIES)),
            permission_digests: Mutex::new(Bounded::new(256)),
            permission_files: Mutex::new(Bounded::new(PERMISSION_FILE_CACHE_ENTRIES)),
            last_maintenance: Mutex::new(Instant::now()),
            maintenance_running: AtomicBool::new(false),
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
        let remote_head = self.check_head(remote_url, authorization).await?;
        self.fetch_if_needed(remote_url, authorization, &remote_head, cause)
            .await
    }

    /// Check only the upstream branch head. No local lock or Git subprocess is used.
    pub async fn check_head(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
    ) -> Result<String> {
        let auth = authorization.map(Secret::new);
        self.remote_head(remote_url, auth.as_ref()).await
    }

    /// Fetch missing objects and publish the checked head. The lock is taken only when the
    /// cached local head differs from the checked upstream head.
    pub async fn fetch_if_needed(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<SyncReport> {
        validate_oid(remote_head)?;
        let start = Instant::now();
        let remote_oid = parse_oid(remote_head).context("invalid upstream head")?;
        if self.path.join("HEAD").exists()
            && self.cached_head().await.as_deref() == Some(remote_head)
        {
            let report = SyncReport {
                before: Some(remote_oid),
                after: remote_oid,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            report.log(cause);
            return Ok(report);
        }
        let _guard = self.write_lock.lock().await;
        self.prepare_repository().await?;
        let before = self.read_head().await.ok().and_then(|s| parse_oid(&s));
        if before == Some(remote_oid) {
            let report = SyncReport {
                before,
                after: remote_oid,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            *self.head.lock().await = Some(remote_head.to_string());
            report.log(cause);
            return Ok(report);
        }
        let bytes_before = self.object_bytes().await.unwrap_or(0);
        let auth = authorization.map(Secret::new);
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
        let bytes_after = self.object_bytes().await.unwrap_or(bytes_before);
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
        if let Some(before_oid) = before {
            let before_text = hex_oid(before_oid);
            let after_text = hex_oid(after);
            let ancestor = run(self.git(None).args([
                "merge-base",
                "--is-ancestor",
                &before_text,
                &after_text,
            ]))
            .await
            .is_ok();
            if before_oid != after && !ancestor {
                tracing::warn!("ALERT upstream rewind detected for reference repository");
            }
        }
        let changed = before != Some(after);
        let report = SyncReport {
            before,
            after,
            bytes: bytes_after.saturating_sub(bytes_before),
            duration: start.elapsed(),
            changed,
        };
        *self.head.lock().await = Some(after_s);
        report.log(cause);
        Ok(report)
    }

    async fn prepare_repository(&self) -> Result<()> {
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
        let valid = if self.path.join("HEAD").exists() {
            let output = run(self.git(None).args(["rev-parse", "--is-bare-repository"]))
                .await
                .unwrap_or_default();
            String::from_utf8_lossy(&output).trim() == "true"
        } else {
            false
        };
        if !valid && self.path.exists() {
            let metadata = tokio::fs::symlink_metadata(&self.path).await?;
            if metadata.is_dir() {
                tokio::fs::remove_dir_all(&self.path).await?;
            } else {
                tokio::fs::remove_file(&self.path).await?;
            }
        }
        if !self.path.join("HEAD").exists() {
            private_dir(&self.path)?;
            run(self.git(None).args(["init", "--bare", "-q"])).await?;
        }
        private_dir(&self.path)?;
        Ok(())
    }

    async fn object_bytes(&self) -> Result<u64> {
        let out = run(self.git(None).args(["count-objects", "-v"])).await?;
        Ok(String::from_utf8(out)?
            .lines()
            .filter_map(|line| line.strip_prefix("size-pack: "))
            .filter_map(|value| value.trim().parse::<u64>().ok())
            .next()
            .unwrap_or(0)
            .saturating_mul(1024))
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
        let body = ls_refs_request_body(&self.tenant.branch);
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
        self.maintain_locked().await
    }

    async fn maintain_locked(&self) -> Result<()> {
        if !self.path.join("HEAD").exists() {
            return Ok(());
        }
        run(self
            .git(None)
            .args(["reflog", "expire", "--expire=1.hour.ago", "--all"]))
        .await?;
        run(self.git(None).args(["repack", "-Ad"])).await?;
        run(self.git(None).args(["prune", "--expire=1.hour.ago"])).await?;
        *self.last_maintenance.lock().await = Instant::now();
        Ok(())
    }

    async fn maintenance_due(&self) -> bool {
        self.last_maintenance.lock().await.elapsed() >= MAINTENANCE_INTERVAL
    }

    /// Schedule maintenance outside the request's synchronization budget. The task takes the
    /// same per-repository write lock as fetches, so a maintenance run cannot overlap a write.
    pub fn schedule_maintenance(self: &Arc<Self>) {
        if self.maintenance_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let repository = Arc::clone(self);
        tokio::spawn(async move {
            if repository.maintenance_due().await {
                if let Err(error) = repository.maintain().await {
                    tracing::warn!("reference repository maintenance failed: {error}");
                }
            }
            repository
                .maintenance_running
                .store(false, Ordering::Release);
        });
    }

    pub async fn all_paths_at(&self, head: &str) -> Result<Vec<String>> {
        validate_oid(head)?;
        let cached = self.paths.lock().await.get(&head.to_string());
        if let Some(paths) = cached {
            return Ok((*paths).clone());
        }
        let out = run(self
            .git(None)
            .args(["ls-tree", "-r", "-z", "--name-only", head]))
        .await?;
        let raw_bytes = out.len();
        let paths: Vec<String> = String::from_utf8(out)?
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
        if raw_bytes <= MAX_CACHED_PATHS_BYTES {
            self.paths
                .lock()
                .await
                .insert(head.to_string(), Arc::new(paths.clone()));
        }
        Ok(paths)
    }

    /// Read every `.permissions` file and every path under `.org/` at a commit.
    pub async fn permission_files_at(&self, head: &str) -> Result<Vec<(String, String)>> {
        validate_oid(head)?;
        let tree = self.permission_tree_digest(head).await?;
        if let Some(files) = self.permission_files.lock().await.get(&tree) {
            return Ok(files);
        }
        let entries = self.permission_entries_at(head).await?;
        let mut files = Vec::new();
        for (path, oid, _) in entries {
            let body = run(self.git(None).args(["cat-file", "blob", oid.as_str()])).await?;
            files.push((path.to_string(), String::from_utf8(body)?));
        }
        self.permission_files
            .lock()
            .await
            .insert(tree, files.clone());
        Ok(files)
    }

    pub async fn permission_tree_digest(&self, head: &str) -> Result<String> {
        validate_oid(head)?;
        if let Some(digest) = self.permission_digests.lock().await.get(&head.to_string()) {
            return Ok(digest);
        }
        let entries = self.permission_entries_at(head).await?;
        let mut canonical = Vec::new();
        for (path, oid, _) in entries {
            canonical.extend_from_slice(path.as_bytes());
            canonical.push(0);
            canonical.extend_from_slice(oid.as_bytes());
            canonical.push(0);
        }
        let value = digest(&SHA256, &canonical)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.permission_digests
            .lock()
            .await
            .insert(head.to_string(), value.clone());
        Ok(value)
    }

    async fn permission_entries_at(&self, head: &str) -> Result<Vec<(String, String, u64)>> {
        let out = run(self
            .git(None)
            .args(["ls-tree", "-r", "-z", "-l", "--full-tree", head]))
        .await?;
        let mut entries = Vec::new();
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
                || !(acl::permissions_dir(path).is_some() || path.starts_with(".org/"))
            {
                continue;
            }
            if size > acl::push_policy::MAX_RIGHTS_FILE_BYTES {
                bail!("permission file exceeds the configured size limit")
            }
            entries.push((path.to_string(), oid.to_string(), size));
        }
        Ok(entries)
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
            "--parents",
            &format!("--max-count={limit}"),
            head,
        ]))
        .await?;
        let mut result = Vec::new();
        for commit in String::from_utf8(out)?.lines() {
            let mut fields = commit.split_whitespace();
            let commit_id = fields.next().context("missing commit id")?;
            result.push((commit_id.to_string(), fields.map(str::to_string).collect()));
        }
        Ok(result)
    }

    /// Read first-parent main history and exact renames from the local bare repository.
    pub async fn exact_renames_at(
        &self,
        head: &str,
        limit: usize,
    ) -> Result<Vec<gitacl_core::CommitRenames>> {
        validate_oid(head)?;
        let max_count = limit.to_string();
        let out = run(self.git(None).args([
            "log",
            "--first-parent",
            "--max-count",
            &max_count,
            "--raw",
            "--no-renames",
            "-z",
            "--format=commit %H %P",
            head,
        ]))
        .await?;
        let text = String::from_utf8(out)?;
        type Entry = (
            String,
            Vec<String>,
            Vec<(String, String)>,
            Vec<(String, String)>,
        );
        let mut result = Vec::new();
        let mut current: Option<Entry> = None;
        let finish = |entry: Option<Entry>, output: &mut Vec<gitacl_core::CommitRenames>| {
            if let Some((commit, parents, deleted, added)) = entry {
                output.push(gitacl_core::CommitRenames {
                    commit,
                    parents,
                    renames: gitacl_core::pair_renames(&deleted, &added),
                });
            }
        };
        let records: Vec<&str> = text.split('\0').collect();
        let mut index = 0;
        while index < records.len() {
            let record = records[index].trim_start_matches(['\n', '\r']);
            if let Some(rest) = record.strip_prefix("commit ") {
                finish(current.take(), &mut result);
                let mut fields = rest.split_whitespace();
                let commit = fields.next().context("missing commit id")?.to_string();
                let parents = fields.map(str::to_string).collect();
                current = Some((commit, parents, Vec::new(), Vec::new()));
                index += 1;
                continue;
            }
            let Some((_, _, deleted, added)) = current.as_mut() else {
                index += 1;
                continue;
            };
            if !record.starts_with(':') || index + 1 >= records.len() {
                index += 1;
                continue;
            }
            let fields: Vec<&str> = record[1..].split_whitespace().collect();
            if fields.len() < 5 {
                index += 1;
                continue;
            }
            let old_oid = fields[2];
            let new_oid = fields[3];
            let status = fields[4].as_bytes().first().copied();
            let path = records[index + 1].trim_start_matches(['\n', '\r']);
            match status {
                Some(b'R') => {
                    deleted.push((path.to_string(), old_oid.to_string()));
                    added.push((path.to_string(), new_oid.to_string()));
                }
                Some(b'D') => {
                    deleted.push((path.to_string(), old_oid.to_string()));
                }
                Some(b'A') => {
                    added.push((path.to_string(), new_oid.to_string()));
                }
                _ => {}
            }
            index += 2;
        }
        finish(current, &mut result);
        Ok(result)
    }

    pub async fn rights_history(
        &self,
        head: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<String>)>> {
        validate_oid(head)?;
        let out = run(self.git(None).args([
            "log",
            "--first-parent",
            "--format=%H %P",
            &format!("--max-count={limit}"),
            head,
            "--",
            ".permissions",
            ":(glob)**/.permissions",
            ".org",
        ]))
        .await?;
        let mut result = Vec::new();
        for commit in String::from_utf8(out)?.lines() {
            let mut fields = commit.split_whitespace();
            let id = fields.next().context("missing commit id")?;
            result.push((id.to_string(), fields.map(str::to_string).collect()));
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

fn ls_refs_request_body(branch: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(pkt_line(b"command=ls-refs\n"));
    body.extend_from_slice(b"0001");
    body.extend(pkt_line(b"peel\n"));
    body.extend(pkt_line(b"symrefs\n"));
    body.extend(pkt_line(
        format!("ref-prefix refs/heads/{branch}\n").as_bytes(),
    ));
    body.extend_from_slice(b"0000");
    body
}

fn parse_advertised_head(body: &[u8], branch: &str) -> Result<String> {
    let wanted = format!("refs/heads/{branch}");
    let mut offset = 0;
    while offset + 4 <= body.len() {
        let length = usize::from_str_radix(
            std::str::from_utf8(&body[offset..offset + 4]).context("invalid pkt-line length")?,
            16,
        )
        .context("invalid pkt-line length")?;
        offset += 4;
        if length == 0 || length == 1 || length == 2 {
            continue;
        }
        if length < 4 || offset + length - 4 > body.len() {
            bail!("invalid pkt-line framing")
        }
        let payload = &body[offset..offset + length - 4];
        offset += length - 4;
        let payload_text = String::from_utf8_lossy(payload);
        let line = payload_text.split('\0').next().unwrap_or("").trim();
        if line.starts_with("# service=") {
            continue;
        }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadCheckError {
    Denied(u16),
    Unavailable(String),
}

impl std::fmt::Display for HeadCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied(code) => write!(f, "upstream refused access (HTTP {code})"),
            Self::Unavailable(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for HeadCheckError {}

#[derive(Default)]
struct CheckState {
    running: bool,
    generation: u64,
    last: Option<(u64, Result<String, HeadCheckError>)>,
}

struct GenerationGuard<'a> {
    checker: &'a SharedHeadChecker,
    generation: u64,
    completed: bool,
}

impl Drop for GenerationGuard<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut state = self.checker.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation == self.generation && state.running {
            state.running = false;
            drop(state);
            self.checker.done.notify_waiters();
        }
    }
}

/// Shared head checks. Calls arriving during generation `g` wait for `g`, then share exactly one
/// successor check when `g` succeeds. A failed generation is propagated to every waiter without a
/// retry stampede.
pub struct SharedHeadChecker {
    state: std::sync::Mutex<CheckState>,
    done: Notify,
}
impl Default for SharedHeadChecker {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new(CheckState::default()),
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
        let (arrival_generation, leader_guard) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.running {
                (state.generation, None)
            } else {
                state.running = true;
                state.generation += 1;
                let generation = state.generation;
                (
                    generation,
                    Some(GenerationGuard {
                        checker: self,
                        generation,
                        completed: false,
                    }),
                )
            }
        };
        if let Some(guard) = leader_guard {
            return self.run_generation(guard, timeout, operation).await;
        }
        loop {
            let notified = self.done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let successor_guard = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.running {
                    None
                } else {
                    if let Some((generation, result)) = &state.last {
                        if *generation > arrival_generation {
                            return result.clone().map_err(anyhow::Error::new);
                        }
                        if *generation == arrival_generation {
                            if let Err(error) = result {
                                return Err(anyhow::Error::new(error.clone()));
                            }
                        }
                    }
                    // Start a new generation either as the sole successor after an `Ok` check, or
                    // to recover if the leader of `arrival_generation` was cancelled mid-flight.
                    state.running = true;
                    state.generation += 1;
                    Some(GenerationGuard {
                        checker: self,
                        generation: state.generation,
                        completed: false,
                    })
                }
            };
            if let Some(guard) = successor_guard {
                return self.run_generation(guard, timeout, operation).await;
            }
            notified.await;
        }
    }

    async fn run_generation<F, Fut>(
        &self,
        mut guard: GenerationGuard<'_>,
        timeout: Duration,
        operation: F,
    ) -> Result<String>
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
            .map_err(classify_head_error);
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.last = Some((guard.generation, public));
            state.running = false;
            guard.completed = true;
        }
        self.done.notify_waiters();
        result
    }
}

fn classify_head_error(error: &anyhow::Error) -> HeadCheckError {
    if let Some(denied) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<UpstreamDenied>())
    {
        HeadCheckError::Denied(denied.0)
    } else {
        HeadCheckError::Unavailable(error.to_string())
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

    #[test]
    fn ls_refs_request_uses_v2_delimiter_framing() {
        let body = ls_refs_request_body("main");
        assert!(body.starts_with(b"0014command=ls-refs\n0001"));
        assert!(!body.starts_with(b"000eversion=2\n"));
        assert!(body.ends_with(b"0000"));
    }

    #[test]
    fn advertised_head_parser_handles_v0_caps_and_v2_packets() {
        let oid = "0123456789012345678901234567890123456789";
        let v0 = [
            pkt_line(format!("{oid} refs/heads/main\0multi_ack\n").as_bytes()),
            b"0000".to_vec(),
        ]
        .concat();
        assert_eq!(parse_advertised_head(&v0, "main").unwrap(), oid);
        let v2 = [
            pkt_line(format!("{oid} refs/heads/main\n").as_bytes()),
            b"0002".to_vec(),
        ]
        .concat();
        assert_eq!(parse_advertised_head(&v2, "main").unwrap(), oid);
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

    fn command(repo: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git failed: {:?}", args);
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn test_repository_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "git-acl-reference-{name}-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn exact_renames_pair_only_equal_blob_content() {
        let root = test_repository_root("renames");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("a"), "one").unwrap();
        command(&source, &["add", "a"]);
        command(&source, &["commit", "-qm", "one"]);
        std::fs::remove_file(source.join("a")).unwrap();
        std::fs::write(source.join("b"), "two").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "different"]);
        std::fs::remove_file(source.join("b")).unwrap();
        std::fs::write(source.join("c"), "two").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "same"]);
        let head = command(&source, &["rev-parse", "HEAD"]);
        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let history = reference.exact_renames_at(&head, 3).await.unwrap();
        assert!(history.iter().any(|commit| {
            commit
                .renames
                .iter()
                .any(|(from, to)| from == "b" && to == "c")
        }));
        assert!(!history.iter().any(|commit| {
            commit
                .renames
                .iter()
                .any(|(from, to)| from == "a" && to == "b")
        }));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn rights_history_preserves_original_parents_for_root_permissions() {
        let root = test_repository_root("rights");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("README"), "one").unwrap();
        command(&source, &["add", "README"]);
        command(&source, &["commit", "-qm", "one"]);
        let first = command(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join(".permissions"), "version: 2\n").unwrap();
        command(&source, &["add", ".permissions"]);
        command(&source, &["commit", "-qm", "rights"]);
        let second = command(&source, &["rev-parse", "HEAD"]);
        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let history = reference.rights_history(&second, 5).await.unwrap();
        assert_eq!(history, vec![(second, vec![first])]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn shared_head_checker_recovers_after_leader_cancelled() {
        let checker = Arc::new(SharedHeadChecker::default());
        let started = Arc::new(Notify::new());
        let leader = {
            let c = checker.clone();
            let s = started.clone();
            tokio::spawn(async move {
                c.check(Duration::from_secs(10), || {
                    let s = s.clone();
                    async move {
                        s.notify_one();
                        std::future::pending::<Result<String>>().await
                    }
                })
                .await
            })
        };
        started.notified().await;
        leader.abort();
        let _ = leader.await;

        let recovered = tokio::time::timeout(
            Duration::from_secs(1),
            checker.check(Duration::from_secs(1), || async { Ok("head-ok".into()) }),
        )
        .await
        .expect("checker must not hang after leader cancellation")
        .unwrap();
        assert_eq!(recovered, "head-ok");
    }

    #[tokio::test]
    async fn shared_head_checker_waiter_takes_over_when_leader_cancelled() {
        let checker = Arc::new(SharedHeadChecker::default());
        let started = Arc::new(Notify::new());
        let leader = {
            let c = checker.clone();
            let s = started.clone();
            tokio::spawn(async move {
                c.check(Duration::from_secs(10), || {
                    let s = s.clone();
                    async move {
                        s.notify_one();
                        std::future::pending::<Result<String>>().await
                    }
                })
                .await
            })
        };
        started.notified().await;

        let waiter = {
            let c = checker.clone();
            tokio::spawn(async move {
                c.check(Duration::from_secs(1), || async {
                    Ok("takeover-ok".into())
                })
                .await
            })
        };
        tokio::task::yield_now().await;
        leader.abort();
        let _ = leader.await;

        let result = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter must not hang when leader is cancelled")
            .unwrap()
            .unwrap();
        assert_eq!(result, "takeover-ok");
    }

    #[tokio::test]
    async fn permission_files_ignore_suffixed_ordinary_files() {
        let root = test_repository_root("perm-suffix");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(source.join("sub")).unwrap();
        std::fs::create_dir_all(source.join(".org")).unwrap();
        std::fs::create_dir_all(source.join("docs")).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join(".permissions"), "version: 2\n").unwrap();
        std::fs::write(source.join("sub/.permissions"), "version: 2\n").unwrap();
        std::fs::write(source.join(".org/users.yaml"), "version: 2\nusers: {}\n").unwrap();
        std::fs::write(
            source.join("docs/report.permissions"),
            vec![b'x'; acl::push_policy::MAX_RIGHTS_FILE_BYTES as usize + 1024],
        )
        .unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "initial"]);
        let head1 = command(&source, &["rev-parse", "HEAD"]);

        std::fs::write(
            source.join("docs/report.permissions"),
            "changed small content\n",
        )
        .unwrap();
        command(&source, &["add", "docs/report.permissions"]);
        command(&source, &["commit", "-qm", "modify ordinary suffixed file"]);
        let head2 = command(&source, &["rev-parse", "HEAD"]);

        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();

        let files1 = reference.permission_files_at(&head1).await.unwrap();
        let paths1: Vec<&str> = files1.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths1.contains(&".permissions"));
        assert!(paths1.contains(&"sub/.permissions"));
        assert!(paths1.contains(&".org/users.yaml"));
        assert!(!paths1.contains(&"docs/report.permissions"));

        let d1 = reference.permission_tree_digest(&head1).await.unwrap();
        let d2 = reference.permission_tree_digest(&head2).await.unwrap();
        assert_eq!(d1, d2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn all_paths_at_returns_unquoted_non_ascii_paths() {
        let root = test_repository_root("unquoted-paths");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(source.join("docs")).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("README.md"), "ascii\n").unwrap();
        std::fs::write(source.join("docs/café.txt"), "utf8\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "utf8 path"]);
        let head = command(&source, &["rev-parse", "HEAD"]);

        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();

        let paths = reference.all_paths_at(&head).await.unwrap();
        assert!(paths.contains(&"README.md".to_string()));
        assert!(
            paths.contains(&"docs/café.txt".to_string()),
            "expected unquoted UTF-8 path in {paths:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn path_cache_retains_at_most_two_generations() {
        let root = test_repository_root("path-cache-cap");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);

        let mut heads = Vec::new();
        for n in 1..=3 {
            std::fs::write(source.join(format!("file-{n}.txt")), format!("{n}\n")).unwrap();
            command(&source, &["add", "-A"]);
            command(&source, &["commit", "-qm", &format!("c{n}")]);
            heads.push(command(&source, &["rev-parse", "HEAD"]));
        }

        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();

        for head in &heads {
            reference.all_paths_at(head).await.unwrap();
        }
        let cache = reference.paths.lock().await;
        assert_eq!(cache.len(), PATH_CACHE_ENTRIES);
        assert!(cache.get(&heads[0]).is_none());
        assert!(cache.get(&heads[1]).is_some());
        assert!(cache.get(&heads[2]).is_some());
        drop(cache);
        let _ = std::fs::remove_dir_all(root);
    }
}
