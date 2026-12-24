//! Signed repository operations. Only bootstrap can run before a directory exists.
//! The web application verifies organization administration and repository write proof
//! before invoking bootstrap. The tenant resolver still checks the session subject.
//!
//! As for a push, the gateway decides who the author and committer are (Q-67): a request never
//! names them. Each write that gets a verdict is recorded in the audit event (`audit.rs`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::process::Output;
use std::sync::Arc;

use acl::push_policy::{
    check_push_with_links, classify_upstream_failure, needs_text, render_refusals, Change, Code,
    Entry, PushCommit, PushContext, Refusal, UpstreamFailure, MAX_RIGHTS_FILE_BYTES,
};
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use gitacl_core::{AuthenticatedIdentity, FanoutRequest, FanoutTarget, Oid, RepoSession};
use serde_json::{json, Value};

use crate::audit;
use crate::facet_read::{caller, json_response};
use crate::proxy::{bad_gateway, text, App};
use crate::push::{
    ci_push_notification, direct_refusal, force_with_lease, git_url, retry_later, upstream_secret,
    Work, TOO_MANY_QUEUED, ZERO_ID,
};
use crate::INTERNAL_FACET_BLOBS_MAX;

/// Author of the first commit of a fixed-repository deployment, which no signed-in person
/// requests (Q-68). A directory name cannot hold brackets, so it is never a person's.
const GATEWAY_AUTHOR: &str = "gitfacet[bot]";

type Reply = Response<Body>;
type Files<'a> = BTreeMap<&'a str, Option<&'a str>>;

/// A write that published nothing, or may not have.
enum Failure {
    /// The request ended before a verdict: no audit event.
    Aborted(Box<Reply>),
    Refused(Vec<Code>, Box<Reply>),
    /// The upstream did not confirm the write: it may have landed.
    Unknown(Box<Reply>),
}

impl From<Reply> for Failure {
    fn from(reply: Reply) -> Self {
        Self::Aborted(Box::new(reply))
    }
}

impl Failure {
    fn refused(code: Code, reply: Reply) -> Self {
        Self::Refused(vec![code], Box::new(reply))
    }

    fn reply(self) -> Reply {
        let (Self::Aborted(reply) | Self::Refused(_, reply) | Self::Unknown(reply)) = self;
        *reply
    }
}

/// A checked request to write one commit on the default branch.
struct RepoWrite<'a> {
    session: &'a RepoSession,
    identity: &'a AuthenticatedIdentity,
    expected: Option<&'a str>,
    files: Files<'a>,
    message: &'a str,
    /// `Some(join)` for an onboarding commit, which the caller's own directory entry authorizes.
    onboarding: Option<bool>,
}

/// What a write learned about its target, for the audit event.
#[derive(Default)]
struct Seen {
    person: Option<String>,
    head: Option<String>,
}

fn bad(message: &str) -> Reply {
    text(StatusCode::BAD_REQUEST, message)
}
fn conflict() -> Reply {
    text(StatusCode::CONFLICT, "git-acl: upstream head changed")
}
fn unavailable() -> Reply {
    text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: access rules unavailable",
    )
}
fn invalid() -> Failure {
    let reply = text(StatusCode::UNPROCESSABLE_ENTITY, "git-acl: invalid commit");
    Failure::refused(Code::Format, reply)
}
fn moved() -> Failure {
    Failure::refused(Code::FastForward, conflict())
}
fn denied() -> Reply {
    text(StatusCode::FORBIDDEN, "git-acl: unauthorized onboarding")
}
fn push_refused(refusals: &[Refusal]) -> Failure {
    let mut reply =
        json_response(json!({"error":"push_refused","refusals":render_refusals(refusals)}));
    *reply.status_mut() = if refusals.iter().any(|r| r.code == Code::Unauthorized) {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    Failure::Refused(refusals.iter().map(|r| r.code).collect(), Box::new(reply))
}

fn files_for(value: &Value, limit: u64) -> Result<Files<'_>, &'static str> {
    let files = value["files"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 1024)
        .ok_or("invalid_files")?;
    let mut result = BTreeMap::new();
    for file in files {
        let path = file["path"]
            .as_str()
            .filter(|path| {
                gitacl_core::replay_check::valid_path(path)
                    && path
                        .split('/')
                        .all(|part| !part.eq_ignore_ascii_case(".git"))
            })
            .ok_or("invalid_path")?;
        let text = match file.get("text") {
            Some(Value::Null) => None,
            Some(Value::String(s)) if s.len() <= 2 * 1024 * 1024 && s.len() as u64 <= limit => {
                Some(s.as_str())
            }
            _ => return Err("invalid_file_text"),
        };
        if result.insert(path, text).is_some() {
            return Err("duplicate_path");
        }
    }
    if result.keys().any(|path| {
        path.match_indices('/')
            .any(|(i, _)| result.contains_key(&path[..i]))
    }) {
        return Err("invalid_path");
    }
    Ok(result)
}

/// The write as requested, before any comparison with the upstream tree. A file the caller cannot
/// write must be refused alike whether it is missing, hidden, or already holds the sent text.
fn requested(files: &Files<'_>) -> PushCommit {
    let changes = files.iter().map(|(&path, contents)| Change {
        path: path.to_owned(),
        old: None,
        new: contents.map(|text| Entry {
            mode: 0o100644,
            oid: String::new(),
            size: text.len() as u64,
            text: needs_text(path).then(|| text.to_owned()),
        }),
    });
    PushCommit {
        id: "pending".into(),
        changes: changes.collect(),
    }
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: gitacl_core::TenantResolver + 'static,
    I: gitacl_core::IdentityProvider + 'static,
    P: gitacl_core::PolicyStore + 'static,
    F: gitacl_core::FacetStore + 'static,
{
    /// `/internal/repo/commit`, or `/internal/repo/bootstrap`. Runs in its own task: a client that
    /// gives up must not stop a write halfway, nor leave it without its audit event.
    pub(crate) async fn internal_repo(
        self: Arc<Self>,
        req: Request<Body>,
        bootstrap: bool,
    ) -> Reply {
        let task = tokio::spawn(async move { self.repo_request(req, bootstrap).await });
        match task.await {
            Ok(reply) => reply.unwrap_or_else(|failure| failure),
            Err(_) => bad_gateway(),
        }
    }

    async fn repo_request(&self, request: Request<Body>, bootstrap: bool) -> Result<Reply, Reply> {
        let path = if bootstrap {
            "/internal/repo/bootstrap"
        } else {
            "/internal/repo/commit"
        };
        let body = self
            .verify_internal_request(request, path, INTERNAL_FACET_BLOBS_MAX)
            .await?;
        let value: Value = serde_json::from_slice(&body).map_err(|_| bad("invalid_json"))?;
        if value.get("author").is_some() || value.get("committer").is_some() {
            return Err(bad("author_not_allowed"));
        }
        let join = bootstrap && value["operation"] == "join";
        let inspect = match (bootstrap, value.get("operation").and_then(Value::as_str)) {
            (true, Some("inspect")) => true,
            (true, Some("commit" | "join")) | (false, None) => false,
            _ => return Err(bad("invalid_operation")),
        };
        let repo = value["repo_path"]
            .as_str()
            .ok_or_else(|| bad("invalid_repo_path"))?;
        // Fixed-repository deployments need no subject for signed bootstrap requests.
        // SaaS rejects an absent subject and receives the verified web caller.
        let identity = if bootstrap && value.get("caller").is_none() {
            AuthenticatedIdentity {
                person: "bootstrap".into(),
                external_subject: String::new(),
                issuer: None,
                email: None,
                machine: false,
                secret_id: None,
                ci_scope: None,
            }
        } else {
            caller(&value).map_err(bad)?
        };
        if (join || self.gw.identity.name() == "oidc")
            && identity
                .issuer
                .as_deref()
                .is_none_or(|iss| iss.trim().is_empty())
        {
            return Err(denied());
        }
        let session = self.internal_session(repo, &identity).await?;
        let branch = session.tenant.default_branch();
        if value["branch"].as_str() != Some(branch) || !gitacl_core::valid_branch(branch) {
            return Err(bad("invalid_branch"));
        }
        let admission = if inspect {
            None
        } else {
            self.admit_push_capacity(&session.tenant, &identity, true)?
        };
        let work = Work::new(&self.gw.cfg.state_dir, upstream_secret(&session))
            .await
            .map_err(|_| unavailable())?;
        let url = git_url(&session.repo_url());
        if inspect {
            let head = remote_head(&work, &url, branch)
                .await
                .map_err(Failure::reply)?;
            if let Some(h) = head.as_deref() {
                fetch_base(&work, &url, branch, h)
                    .await
                    .map_err(Failure::reply)?;
            }
            return inspect_tree(&work, head.as_deref())
                .await
                .map(json_response)
                .map_err(|_| unavailable());
        }
        let expected = match value.get("expected_upstream_head") {
            Some(Value::Null) if bootstrap => None,
            Some(Value::String(h)) if gitacl_core::is_commit_id(h) => Some(h.as_str()),
            _ => return Err(bad("invalid_expected_upstream_head")),
        };
        let files = files_for(&value, self.gw.cfg.max_file_bytes).map_err(bad)?;
        let message = value["message"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 65536 && !s.contains('\0'))
            .ok_or_else(|| bad("invalid_message"))?;
        let (_permit, rate_key) = admission.ok_or_else(unavailable)?;
        let write = RepoWrite {
            session: &session,
            identity: &identity,
            expected,
            files,
            message,
            onboarding: bootstrap.then_some(join),
        };
        let mut seen = Seen::default();
        let written = self
            .write_commit(&write, &work, &url, &rate_key, &mut seen)
            .await;
        let (result, head_after, refusals, reply) = match written {
            Ok(sha) => {
                let reply = json_response(json!({"sha":sha}));
                ("accepted", Some(sha), vec![], Ok(reply))
            }
            Err(Failure::Refused(codes, reply)) => ("refused", None, codes, Err(*reply)),
            Err(Failure::Unknown(reply)) => ("unknown", None, vec![], Err(*reply)),
            Err(Failure::Aborted(reply)) => return Err(*reply),
        };
        audit::Write {
            operation: if bootstrap { "onboarding" } else { "commit" },
            result,
            tenant: &session.tenant,
            identity: &identity,
            person: seen.person.as_deref(),
            default_branch: Some(true),
            head_before: seen.head.as_deref(),
            head_after: head_after.as_deref(),
            refusals,
        }
        .record();
        reply
    }

    /// Checks the write under the repository's write lock, publishes its commit and returns the
    /// commit id, once read back from the upstream.
    async fn write_commit(
        &self,
        write: &RepoWrite<'_>,
        work: &Work,
        url: &str,
        rate_key: &str,
        seen: &mut Seen,
    ) -> Result<String, Failure> {
        let &RepoWrite {
            session,
            identity,
            expected,
            ref files,
            message,
            onboarding,
        } = write;
        let branch = session.tenant.default_branch();
        self.limits.allow_push(rate_key).map_err(|wait| {
            let reply = retry_later(
                StatusCode::TOO_MANY_REQUESTS,
                "git-acl: too many pushes",
                wait.as_secs().max(1),
            );
            Failure::refused(Code::RateLimit, reply)
        })?;
        let lock = self.gw.policy.push_lock(session);
        let guard = tokio::time::timeout(
            std::time::Duration::from_secs(self.gw.cfg.limits.push_queue_secs),
            lock.lock_owned(),
        )
        .await
        .map_err(|_| retry_later(StatusCode::SERVICE_UNAVAILABLE, TOO_MANY_QUEUED, 30))?;
        let mut changed_paths = Vec::new();
        let (tree, author) = if let Some(join) = onboarding {
            let head = remote_head(work, url, branch).await?;
            seen.head = Some(head.clone().unwrap_or_else(|| ZERO_ID.to_owned()));
            if head.as_deref() != expected {
                return Err(moved());
            }
            if let Some(h) = expected {
                fetch_base(work, url, branch, h).await?;
            }
            let unauthorized = || Failure::refused(Code::Unauthorized, denied());
            let before = policy_files(work, expected)
                .await
                .map_err(|_| unauthorized())?;
            let author = onboarded(&before, files, identity, join, expected.is_none())
                .ok_or_else(unauthorized)?;
            if author != GATEWAY_AUTHOR {
                seen.person = Some(author.clone());
            }
            let tree = stage(work, expected, files).await.map_err(|_| invalid())?;
            (tree, author)
        } else {
            let policy = &self.gw.policy;
            let snapshot = policy
                .branches_locked(session)
                .await
                .map_err(|_| unavailable())?;
            let h = snapshot.default_head(branch).ok_or_else(moved)?;
            seen.head = Some(h.to_owned());
            let acl = policy
                .rules_at(session, h)
                .await
                .map_err(|_| unavailable())?;
            let person = Self::resolve_name(&acl, identity)
                .ok()
                .filter(|p| acl.users.contains_key(p))
                .ok_or_else(|| {
                    let reply = text(StatusCode::FORBIDDEN, "git-acl: unauthorized");
                    Failure::refused(Code::Unauthorized, reply)
                })?;
            seen.person = Some(person.clone());
            if expected != Some(h) {
                return Err(moved());
            }
            fetch_base(work, url, branch, h).await?;
            let rights = policy
                .rights_files_at(session, h)
                .await
                .map_err(|_| unavailable())?;
            let paths = policy
                .all_paths_at(session, h)
                .await
                .map_err(|_| unavailable())?;
            let links = work.upstream_links(h).await.map_err(|_| unavailable())?;
            let context = PushContext {
                user: &person,
                base: &acl,
                base_rights: &rights,
                upstream_paths: &paths,
                max_file_bytes: self.gw.cfg.max_file_bytes,
            };
            let mut refusals = check_push_with_links(&context, &[requested(files)], Some(&links));
            refusals.retain(|r| r.code == Code::Unauthorized);
            if !refusals.is_empty() {
                return Err(push_refused(&refusals));
            }
            let tree = stage(work, expected, files).await.map_err(|_| invalid())?;
            // Diff the exact candidate tree against H. No commit exists until it passes.
            let changes = work.changes(Some(h), &tree).await.map_err(|_| invalid())?;
            changed_paths = changes.iter().map(|change| change.path.clone()).collect();
            let candidate = PushCommit {
                id: "pending".into(),
                changes,
            };
            let refusals = check_push_with_links(&context, &[candidate], Some(&links));
            if !refusals.is_empty() {
                return Err(push_refused(&refusals));
            }
            (tree, person)
        };
        let sha = work
            .commit_as(&tree, expected, message, &author, identity.email.as_deref())
            .await
            .map_err(|_| invalid())?;
        let lease = force_with_lease(branch, expected.unwrap_or(""));
        let target = format!("{sha}:refs/heads/{branch}");
        self.record_push(&session.cache_key());
        let push = work
            .output_with_auth(
                &["push", "--porcelain", &lease, url, &target],
                upstream_secret(session),
            )
            .await;
        // A lost push response is ambiguous. Only an uncached read-back proves publication.
        let observed = remote_head(work, url, branch)
            .await
            .map_err(|failure| Failure::Unknown(Box::new(failure.reply())))?;
        if observed.as_deref() != Some(&sha) {
            return Err(unpublished(push, observed.as_deref() == expected, branch));
        }
        // Read-back has proved publication. A failed projection leaves its fence in
        // place, but must never trigger a retry of an already published commit.
        if self.refresh_publication(session, &sha).await.is_err() {
            tracing::warn!(
                error_kind = "sync_unavailable",
                "post-write synchronization unavailable"
            );
        }
        if onboarding.is_none() {
            let body = ci_push_notification(
                session,
                identity,
                branch,
                &sha,
                changed_paths,
                vec![],
                false,
            );
            self.release_write_guard_and_notify_ci(guard, &session.tenant, identity, body)
                .await;
        }
        Ok(sha)
    }

    async fn refresh_publication(&self, session: &RepoSession, sha: &str) -> Result<(), Reply> {
        let branch = session.tenant.default_branch();
        let head = Oid::from_hex(sha).map_err(|_| unavailable())?;
        let facets = &self.gw.facets;
        let registered: Vec<_> = facets
            .registered_facets(&session.cache_key())
            .await
            .map_err(|_| unavailable())?
            .into_iter()
            .filter(|(_, name)| name == branch)
            .collect();
        for (key, _) in &registered {
            facets
                .arm_branch_revocation_fence(key, branch, head)
                .await
                .map_err(|_| unavailable())?;
        }
        let snapshot = self
            .gw
            .policy
            .branches_locked(session)
            .await
            .map_err(|_| unavailable())?;
        if snapshot.default_head(branch) != Some(sha) {
            return Err(conflict());
        }
        self.remember_branches(session, snapshot);
        if registered.is_empty() {
            return Ok(());
        }

        // Recompute access at the published head. Replaying a revoked filter would
        // republish its old contents. New filters are materialized on first read.
        let acl = self
            .gw
            .policy
            .rules_at(session, sha)
            .await
            .map_err(|_| unavailable())?;
        let mut active = HashMap::new();
        for person in acl.users.keys() {
            if let Some(view) = self
                .gw
                .policy
                .view_native_at(session, sha, person)
                .await
                .map_err(|_| unavailable())?
            {
                let periods =
                    gitfacet_engine::periods_codec::from_native_view_checked(&view, |commit| {
                        Oid::from_hex(commit).ok()
                    })
                    .map_err(|_| unavailable())?;
                if !periods.rules.is_empty() {
                    active.insert(periods.filter_hash, periods);
                }
            }
        }
        let mut targets = Vec::new();
        let mut obsolete = Vec::new();
        for (key, branch) in registered {
            if let Some(periods) = active.remove(&key.filter_hash) {
                targets.push(FanoutTarget {
                    key,
                    branch,
                    periods: Some(periods),
                });
            } else {
                obsolete.push((key, branch));
            }
        }
        // The engine clears each fence only after projecting this exact upstream tip.
        let count = targets.len();
        if count > 0 {
            let outcome = facets
                .publish_push_and_fanout(FanoutRequest {
                    upstream_head: head,
                    targets,
                })
                .await
                .map_err(|_| unavailable())?;
            if !outcome.failed.is_empty() || outcome.updated != count {
                return Err(unavailable());
            }
        }
        for (key, branch) in obsolete {
            facets
                .prune_facet_branch(&key, &branch)
                .await
                .map_err(|_| unavailable())?;
        }
        Ok(())
    }
}

/// The branch does not hold the pushed commit. As for a push, only the upstream's own answer on
/// the branch proves a refusal: without one, the commit may have landed, or may still land.
fn unpublished(push: anyhow::Result<Output>, unmoved: bool, branch: &str) -> Failure {
    let (answer, stderr) = match push {
        Ok(out) if !out.status.success() => (
            direct_refusal(&String::from_utf8_lossy(&out.stdout), branch),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
        _ => (None, String::new()),
    };
    let told = format!("{}\n{stderr}", answer.as_deref().unwrap_or_default());
    let cause = classify_upstream_failure(&told, false);
    let status = match cause {
        UpstreamFailure::Conflict => StatusCode::CONFLICT,
        UpstreamFailure::Denied => StatusCode::FORBIDDEN,
        UpstreamFailure::Rejected => StatusCode::UNPROCESSABLE_ENTITY,
        UpstreamFailure::Unknown => StatusCode::BAD_GATEWAY,
    };
    let reply = if unmoved {
        text(status, cause.explanation())
    } else {
        conflict()
    };
    match (answer, cause) {
        (Some(_), UpstreamFailure::Conflict) => Failure::refused(Code::FastForward, reply),
        (Some(_), _) => Failure::refused(Code::Upstream, reply),
        (None, _) => Failure::Unknown(Box::new(reply)),
    }
}

async fn remote_head(work: &Work, url: &str, branch: &str) -> Result<Option<String>, Failure> {
    let refs = work
        .run(&["ls-remote", "--heads", url])
        .await
        .map_err(|_| bad_gateway())?;
    if refs.is_empty() {
        return Ok(None);
    }
    let target = format!("refs/heads/{branch}");
    for line in refs.lines() {
        let (sha, name) = line.split_once('\t').ok_or_else(bad_gateway)?;
        if name == target && gitacl_core::is_commit_id(sha) {
            return Ok(Some(sha.into()));
        }
    }
    // A missing default branch in a populated repository is not an empty repository.
    Err(moved())
}

async fn fetch_base(work: &Work, url: &str, branch: &str, head: &str) -> Result<(), Failure> {
    let refspec = format!("+refs/heads/{branch}:refs/gitfacet/base");
    work.run(&["fetch", "--quiet", "--no-tags", "--depth=1", url, &refspec])
        .await
        .map_err(|_| bad_gateway())?;
    let fetched = work
        .run(&["rev-parse", "refs/gitfacet/base"])
        .await
        .map_err(|_| bad_gateway())?;
    if fetched.trim() != head {
        return Err(moved());
    }
    Ok(())
}

// Work on a private Git index, never a checkout. Preserve every unrelated byte, mode and gitlink.
async fn stage(work: &Work, head: Option<&str>, files: &Files<'_>) -> anyhow::Result<String> {
    work.run_index(&["read-tree", head.unwrap_or("--empty")], b"")
        .await?;
    let listing = String::from_utf8(work.run_index(&["ls-files", "--stage", "-z"], b"").await?)?;
    let mut modes = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    for line in listing.split_terminator('\0') {
        let (meta, path) = line
            .split_once('\t')
            .ok_or_else(|| anyhow::anyhow!("invalid index"))?;
        modes.insert(
            path,
            meta.split_once(' ')
                .ok_or_else(|| anyhow::anyhow!("invalid mode"))?
                .0,
        );
        dirs.extend(path.match_indices('/').map(|(i, _)| &path[..i]));
    }
    let mut updates = String::new();
    for (&path, contents) in files {
        anyhow::ensure!(
            !dirs.contains(path)
                && !path
                    .match_indices('/')
                    .any(|(i, _)| modes.contains_key(&path[..i])),
            "path collision"
        );
        let mode = modes.get(path).copied().unwrap_or("100644");
        anyhow::ensure!(matches!(mode, "100644" | "100755"), "not a regular file");
        if let Some(contents) = contents {
            let oid = String::from_utf8(
                work.run_bytes(&["hash-object", "-w", "--stdin"], contents.as_bytes())
                    .await?,
            )?;
            updates.push_str(&format!("{mode} {}\t{path}\0", oid.trim()));
        } else {
            anyhow::ensure!(modes.contains_key(path), "missing file");
            updates.push_str(&format!("0 {}\t{path}\0", "0".repeat(40)));
        }
    }
    work.run_index(&["update-index", "-z", "--index-info"], updates.as_bytes())
        .await?;
    Ok(
        String::from_utf8(work.run_index(&["write-tree"], b"").await?)?
            .trim()
            .to_owned(),
    )
}

async fn inspect_tree(work: &Work, head: Option<&str>) -> anyhow::Result<Value> {
    let (org, policies): (BTreeMap<_, _>, BTreeMap<_, _>) = policy_files(work, head)
        .await?
        .into_iter()
        .partition(|(path, _)| acl::permissions_dir(path).is_none());
    Ok(json!({"head":head,"policy_files":policies,"org_files":org}))
}

async fn policy_files(work: &Work, head: Option<&str>) -> anyhow::Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    if let Some(h) = head {
        let listing = work.run(&["ls-tree", "-r", "-t", "-l", "-z", h]).await?;
        for entry in listing.split_terminator('\0') {
            let (meta, path) = entry
                .split_once('\t')
                .ok_or_else(|| anyhow::anyhow!("invalid tree"))?;
            let fields: Vec<_> = meta.split_whitespace().collect();
            anyhow::ensure!(fields.len() == 4, "invalid tree");
            if !acl::is_policy_file(path) {
                continue;
            }
            anyhow::ensure!(
                matches!(fields[0], "100644" | "100755")
                    && fields[3].parse::<usize>()? <= MAX_RIGHTS_FILE_BYTES as usize,
                "invalid policy file"
            );
            let value = work.run(&["cat-file", "blob", fields[2]]).await?;
            files.insert(path.to_owned(), value);
        }
    }
    Ok(files)
}

// Called under the push lock against the fetched lease. Stage accepts regular
// files only, preserves modes, and rejects path collisions. Apply exactly the
// same replacements to the policy map before checking the semantic delta.
//
// Returns the name the commit is recorded under, or `None` to refuse. No directory lists the
// caller yet (Q-68), so the name comes from the only entry this very commit adds, once proved
// bound to the authenticated issuer and subject. Without a subject it is `GATEWAY_AUTHOR`, for an
// empty directory only.
fn onboarded(
    before: &BTreeMap<String, String>,
    files: &Files<'_>,
    identity: &AuthenticatedIdentity,
    join: bool,
    empty: bool,
) -> Option<String> {
    use acl::{Acl, Role, IDENTITIES_PATH, USERS_PATH};
    let has_directory = before.contains_key(IDENTITIES_PATH) || before.contains_key(USERS_PATH);
    if join != has_directory || identity.machine {
        return None;
    }
    let mut proposed = before.clone();
    for (&path, contents) in files {
        match (path, contents) {
            (".permissions" | IDENTITIES_PATH, Some(text)) => {
                proposed.insert(path.to_owned(), text.to_string());
            }
            (USERS_PATH, None) if join && before.contains_key(USERS_PATH) => {
                proposed.remove(path);
            }
            ("README.md", Some(_)) if empty => {}
            _ => return None,
        }
    }
    let parse = |files: &BTreeMap<String, String>| {
        Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())))
    };
    let after = parse(&proposed).ok()?;
    if after.directory_path != IDENTITIES_PATH {
        return None;
    }
    let mut original = before.clone();
    if !join {
        // An existing individual grant must not become valid merely by claiming that name.
        original.insert(
            IDENTITIES_PATH.into(),
            "version: 3\nidentities: {}\n".into(),
        );
    }
    let old = parse(&original).ok()?;
    let root = after.perms.get("")?;
    let mut expected = old.perms.get("").cloned().unwrap_or_else(|| {
        acl::parse_permissions(".permissions", "version: 2\ngrants: {}\n").expect("empty root")
    });
    // A fixed-repository deployment can initialize an empty, unowned directory.
    if identity.external_subject.is_empty() {
        let unowned = !join && before.is_empty() && after.users.is_empty() && root == &expected;
        return unowned.then(|| GATEWAY_AUTHOR.to_owned());
    }
    let issuer = identity
        .issuer
        .as_deref()
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())?;
    if old
        .resolve_person(acl::Claimed {
            issuer: Some(issuer),
            subject: &identity.external_subject,
            email: identity.email.as_deref(),
            derived: &identity.person,
            machine: false,
        })
        .is_ok()
        || after.users.len() != old.users.len() + 1
        || old
            .users
            .iter()
            .any(|(name, user)| after.users.get(name) != Some(user))
    {
        return None;
    }
    let (name, user) = after
        .users
        .iter()
        .find(|(name, _)| !old.users.contains_key(*name))?;
    if user.kind != acl::IdentityKind::User
        || !acl::onboarding_entry_without_admin(&proposed[IDENTITIES_PATH], name)
        || user.admin
        || user.iss.as_deref() != Some(issuer)
        || user.sub.as_deref() != Some(&identity.external_subject)
        || user
            .email
            .as_ref()
            .is_some_and(|email| Some(email) != identity.email.as_ref())
        || expected
            .folder
            .grants
            .insert(name.clone(), Role::Admin)
            .is_some()
    {
        return None;
    }
    if !join && !old.perms.contains_key("") && root.folder.grants.get("@all") == Some(&Role::Read) {
        expected.folder.grants.insert("@all".into(), Role::Read);
    }
    (root == &expected).then(|| name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_directory_can_list_the_gateway_as_a_person() {
        assert!(!acl::is_valid_name(GATEWAY_AUTHOR));
    }

    #[test]
    fn only_an_answer_of_the_upstream_proves_a_refusal() {
        use std::os::unix::process::ExitStatusExt;
        let push = |code: i32, stdout: &str, stderr: &str| {
            Ok(Output {
                status: std::process::ExitStatus::from_raw(code << 8),
                stdout: stdout.into(),
                stderr: stderr.into(),
            })
        };
        let rejected = |why: &str| format!("To x\n!\tabc:refs/heads/main\t[{why})\nDone\n");
        let stale = rejected("rejected] (stale info");
        let hook = rejected("remote rejected] (pre-receive hook declined");
        let odd = rejected("remote rejected] (failed");
        let lost = || Err(anyhow::anyhow!("timeout"));
        let landed = "To x\n \tabc:refs/heads/main\ta..b\nDone\n";
        for (push, unmoved, status, refusal) in [
            (push(1, &stale, ""), true, 409, Some(Code::FastForward)),
            (push(1, &stale, ""), false, 409, Some(Code::FastForward)),
            (push(1, &hook, ""), true, 422, Some(Code::Upstream)),
            (push(1, &odd, ""), true, 502, Some(Code::Upstream)),
            (push(128, "", "returned error: 403"), true, 403, None),
            (push(1, "", "the remote end hung up"), false, 409, None),
            (push(0, landed, ""), false, 409, None),
            (push(0, landed, ""), true, 502, None),
            (lost(), true, 502, None),
        ] {
            let failure = unpublished(push, unmoved, "main");
            match (&failure, refusal) {
                (Failure::Refused(codes, _), Some(code)) => assert_eq!(codes, &[code]),
                (Failure::Unknown(_), None) => {}
                _ => panic!("wrong verdict, {refusal:?} expected"),
            }
            assert_eq!(failure.reply().status().as_u16(), status);
        }
    }
}
