//! Push handling: full validation by the gateway, local replay, then one conditional upstream
//! write.
//!
//! Both Git advertisements use the same visible tips. Receive-pack checks a single branch
//! or tag command under the repository write lock, against the fresh default-branch policy. The
//! incoming pack can borrow only caller-visible history. A separate private repository
//! checks the upstream range for rewrites and deletes and replays authorized changes onto
//! the full source tree. Every operation uses one exact lease (empty for creation).
//!
//! After each attempt, uncached read-back has ten seconds to confirm the new tip, a
//! bounded descendant, or absence for deletion. Positive evidence wins over the command
//! status. A stale lease gets fetch-first. Uncertain writes get push-outcome-unknown.
//! Only fixed messages reach the caller, including a warning if the projected tip differs.
//!
//! Keepalive (#85, like Git's `receive.keepAlive`): validation and publication run after the body is fully
//! read. With side-band negotiated and `GITACL_PUSH_KEEPALIVE_SECS` > 0, they run in their own
//! task (holding the push permit); if they last longer than the interval, the response starts
//! (HTTP 200) with the empty side-band packet [`KEEPALIVE`], repeated at each interval, then the
//! final status. An error response produced after that start is sent as a failed Git status
//! carrying its fixed `git-acl: ` line ([`relayable`]). Dropping the response (client gone,
//! shutdown deadline) aborts the task before the upstream write starts, as a dropped handler
//! was cancelled before; after that, the task runs to its outcome and logs it ([`PushTask`]).

mod author;
mod pulls;
mod tags;

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};

use acl::push_policy::{
    check_branch_push_with_links, check_push_with_links, classify_upstream_failure, needs_text,
    render_refusals, Change, Code, Entry, PushCommit, PushContext, Refusal, UpstreamFailure,
    UpstreamLinks, MAX_RIGHTS_FILE_BYTES, MODE_GITLINK, MODE_SYMLINK,
};
use acl::symlink::{Node, MAX_TARGET_BYTES};
use anyhow::{bail, Context, Result};
use axum::body::Body;
use axum::http::{header, HeaderMap, Request, Response, StatusCode};
use gitacl_core::gitcmd::{self, Input};
use gitacl_core::{
    is_commit_id, private_dir, AclStore, AuthenticatedIdentity, FacetKey, FacetStore,
    FanoutRequest, FanoutTarget, IdentityProvider, Oid, PolicyStore, ProjectRequest,
    ProjectionMode, RepoSession, Secret, TenantContext, TenantResolver,
};
use ring::digest;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::audit;
use crate::limits::{PushPermit, PUSH_RETRY_AFTER_SECS};
use crate::log_id;
use crate::pktline;
use crate::proxy::{bad_gateway, no_store, text, unavailable, App, ACCESS_DENIED};
use crate::tags::AdvertisedTags;
use crate::telemetry::{self, Phase, PhaseOutcome};

/// Fixed name of the push step that failed, attached to an error so that it can be logged
/// without its text (paths, `git` output).
#[derive(Debug, Clone, Copy)]
struct PushStep(&'static str);

impl std::fmt::Display for PushStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// Step recorded on `e`, or `other`.
fn failed_step(e: &anyhow::Error) -> &'static str {
    e.downcast_ref::<PushStep>().map_or("other", |step| step.0)
}

/// Declared length of Git's pre-flight request (body `0000`).
const PREFLIGHT_LEN: u64 = 4;
pub(crate) const ZERO_ID: &str = "0000000000000000000000000000000000000000";
/// Slack for ref commands beyond the maximum packfile size.
const COMMANDS_SLACK: usize = 1 << 20;
/// `ng` reason displayed by git (`! [remote rejected] main -> main (…)`).
const NG_REASON: &str = "denied by git-acl";
/// `ng` reason when the outcome of a write is unknown: never worded as a refusal (#83).
const UNKNOWN_REASON: &str = "push outcome unknown";
const OUTCOME_UNKNOWN: &str =
    "git-acl: push outcome unknown: run git fetch to check whether your commit is on main";
/// Line sent when the upstream tip can neither confirm nor rule out the write (#83).
fn outcome_unknown(branch: &str) -> String {
    format!(
        "git-acl: push outcome unknown: run git fetch to check whether your commit is on {branch}"
    )
}
/// Unknown-outcome line for any accepted command, falling back to the default branch wording.
fn command_outcome_unknown(name: &str) -> Option<String> {
    command_branch(name)
        .map(outcome_unknown)
        .or_else(|| tags::command_tag(name).map(tags::outcome_unknown))
}
/// Warning sent with an accepted push whose view of the written commit is not the client's commit.
const VIEW_DIFFERS: &str = "git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run gfct sync before your next push";
/// Total time spent reading the upstream tip back after a write attempt (#83).
const READ_BACK_BUDGET: Duration = Duration::from_secs(10);
const READ_BACK_FIRST_DELAY: Duration = Duration::from_millis(250);
const READ_BACK_MAX_DELAY: Duration = Duration::from_secs(2);
/// Reads of the base H in a row, spaced by at least [`REFUSAL_READ_GAP`], before a failed
/// write with an explicit upstream answer is refused (#83): one stale read never refuses.
const REFUSAL_READS: u32 = 2;
const REFUSAL_READ_GAP: Duration = Duration::from_secs(1);
/// Commits at most between H and a newer upstream tip to relate it to the written commit (#83);
/// beyond it, the outcome is unknown.
const ANCESTRY_MAX_COMMITS: usize = 100;
/// Both Smart HTTP and signed web commits report the actual published diff.
pub(crate) fn ci_push_notification(
    s: &RepoSession,
    identity: &AuthenticatedIdentity,
    target_branch: &str,
    tip: &str,
    changed_paths: Vec<String>,
    unmerged_commits: Vec<String>,
    unmerged_commits_truncated: bool,
) -> Vec<u8> {
    let is_main = target_branch == s.tenant.default_branch();
    serde_json::to_vec(&json!({"trigger_event": if is_main { "push:main" } else { "push:branch" }, "repo_id": s.tenant.repo, "ref": target_branch, "head_sha": tip, "trigger_identity": identity.person, "changed_paths": changed_paths, "unmerged_commits": unmerged_commits, "unmerged_commits_truncated": unmerged_commits_truncated, "permissions_changed": is_main && changed_paths.iter().any(|path| path == ".permissions" || path.ends_with("/.permissions"))})).unwrap_or_default()
}

/// Bytes at most written by the ancestry fetch (#83): file size limit set on the git process
/// and its children (`RLIMIT_FSIZE`), objects kept in a single pack (`fetch.unpackLimit=1`),
/// so the limit bounds the whole download. Beyond it, git is stopped and the outcome is unknown.
const ANCESTRY_MAX_BYTES: u64 = 50 << 20;
impl<T, I, P, F> App<T, I, P, F>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    pub(crate) async fn notify_ci_push_unlocked(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        body: Vec<u8>,
    ) {
        if self
            .gw
            .tenants
            .notify_ci_push(tenant, identity, &body)
            .await
            .is_err()
        {
            tracing::warn!(
                error_kind = "ci_dispatch_unavailable",
                "CI notification unavailable after accepted push"
            );
        }
    }

    pub(crate) async fn release_write_guard_and_notify_ci(
        &self,
        write_guard: tokio::sync::OwnedMutexGuard<()>,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        body: Vec<u8>,
    ) {
        drop(write_guard);
        self.notify_ci_push_unlocked(tenant, identity, body).await;
    }

    async fn rollback_inserted_provenance(
        &self,
        session: &RepoSession,
        identity: &AuthenticatedIdentity,
        inserted: &[String],
        person: &str,
    ) {
        if inserted.is_empty() {
            return;
        }
        let _ = self
            .gw
            .tenants
            .rollback_branch_pushers(&session.tenant, identity, inserted, person)
            .await;
    }
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    /// `GET info/refs?service=git-receive-pack`.
    pub(crate) async fn receive_advertise(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
    ) -> Response<Body> {
        let snapshot = match self.current_branches(s).await {
            Ok(snapshot) => snapshot,
            Err(r) => return r,
        };
        let policy = match self.resolve_main_policy(s, identity, &snapshot).await {
            Ok(Some(policy)) => policy,
            Ok(None) => {
                crate::proxy::log_view_denial(
                    identity,
                    "access_denied",
                    "access_denied",
                    "push advertisement access denied",
                );
                return text(StatusCode::FORBIDDEN, ACCESS_DENIED);
            }
            Err(response) => return response,
        };
        let views = match self
            .visible_branch_views(s, identity, &snapshot, &policy)
            .await
        {
            Ok(views) => views,
            Err(response) => return response,
        };
        let refs: Vec<_> = views
            .iter()
            .map(|view| (view.branch.as_str(), Some(view.tip.as_str())))
            .collect();
        // Branch pushes stay available when tags are not: the failure is logged as an alert.
        let tags = self
            .caller_tags(s, &policy, &views)
            .await
            .unwrap_or_default();
        let tags = AdvertisedTags::new(&tags, false);
        tracing::info!(user_id = %log_id(&identity.person), branches = refs.len(), rest = %"info/refs", "push: advertise");
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-receive-pack-advertisement",
                )
                .body(Body::from(
                    pktline::build_receive_advertisement_for_branches_with_default(
                        s.tenant.default_branch(),
                        &refs,
                        &tags.lines(),
                    ),
                ))
                .unwrap(),
        )
    }

    /// Admission of a push (#81), called by [`App::handle`] as soon as the identity and the
    /// workspace are known: before upload-pack, the tip read and the body, so that an extra push
    /// is refused at once and never waits behind a read. In this order:
    ///
    /// 1. Directory, **from memory only**: if the rules at the tip last read are in the cache
    ///    and the identity is absent from `.org/users.yaml`, the same `403` as [`App::person`],
    ///    before any limit or permit. If they are not in memory, nothing is loaded here: the
    ///    request continues and [`App::person`] checks it after the native policy check, as before.
    /// 2. Rate limit per workspace and identity (SEC-10, SEC-15), keyed by the authenticated
    ///    subject: `429` with `Retry-After` and the `rate-limit` refusal line. A push request is
    ///    checked here, but counted only after its body and commands have been accepted; the
    ///    advertisement (`GET info/refs`, first request of every push, whose error body git
    ///    prints) and Git's `0000` pre-flight request (declared length 4) are checked, not
    ///    counted. A saturated push permit therefore never burns the identity's quota.
    /// 3. Push permit (`GITACL_MAX_CONCURRENT_PUSHES`), for a push request only, never for the
    ///    advertisement nor the pre-flight request (which only checks access, and whose body
    ///    `receive` then caps at 4 bytes): `503` with `Retry-After: 1`. It is held until the
    ///    push response is built.
    pub(crate) fn admit_push(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        headers: &HeaderMap,
        post: bool,
    ) -> Result<Option<(PushPermit, String)>, Response<Body>> {
        let repo = tenant.cache_key();
        // Only the default directory can reject a caller at admission.
        if let Some((snapshot, _)) = self.last_branches.lock().unwrap().get(&repo) {
            if let Some(head) = snapshot.default_head(tenant.default_branch()) {
                if let Some(Ok(acl)) = self.gw.policy.cached_rules(&repo, head) {
                    Self::name_in(&acl, identity)?;
                }
            }
        }
        let declared = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let preflight = post && declared == Some(PREFLIGHT_LEN);
        self.admit_push_capacity(tenant, identity, post && !preflight)
    }

    /// Signed writes and receive-pack share the same subject quota and repo pool.
    pub(crate) fn admit_push_capacity(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        writing: bool,
    ) -> Result<Option<(PushPermit, String)>, Response<Body>> {
        let key = format!(
            "{}\u{0}{}\u{0}{}",
            tenant.id,
            identity.issuer.as_deref().unwrap_or(""),
            identity.external_subject
        );
        if let Err(wait) = self.limits.check_push(&key) {
            tracing::info!(user_id = %log_id(&identity.person), "push refused: rate limit");
            let branch_ref = format!("refs/heads/{}", tenant.default_branch());
            return Err(retry_later(
                StatusCode::TOO_MANY_REQUESTS,
                &Refusal::with(branch_ref, Code::RateLimit, TOO_MANY).line(),
                wait.as_secs().max(1),
            ));
        }
        if !writing {
            return Ok(None);
        }
        let permit = self
            .limits
            .try_push_for_repo(tenant.cache_key().as_str())
            .ok_or_else(|| {
                tracing::info!(user_id = %log_id(&identity.person), "push refused: too many concurrent pushes");
                retry_later(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: too many pushes in progress, try again",
                    PUSH_RETRY_AFTER_SECS,
                )
            })?;
        Ok(Some((permit, key)))
    }

    /// `POST git-receive-pack`, admitted by [`App::admit_push`]: with a permit (`permit`), or
    /// without one for Git's pre-flight request, whose body is then capped at 4 bytes and must
    /// be exactly `0000` (a request declaring 4 bytes cannot carry a push).
    ///
    /// Once the body is read, a client that negotiated `side-band-64k` gets Git's keepalive
    /// packet when the processing lasts longer than `GITACL_PUSH_KEEPALIVE_SECS` (#85): the
    /// response then starts (`200`) and the result follows in the Git status ([`Streamed`]).
    pub(crate) async fn receive(
        self: &Arc<Self>,
        session: RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        req: Request<Body>,
        admission: Option<(PushPermit, String)>,
    ) -> Response<Body> {
        let (permit, rate_key) = admission
            .map(|(permit, key)| (Some(permit), Some(key)))
            .unwrap_or((None, None));
        let received = Instant::now();
        let s = &session;
        let preflight_only = permit.is_none();
        let app = self;
        let branch_ref = format!("refs/heads/{}", s.tenant.default_branch());
        let limit = app
            .gw
            .cfg
            .max_push_bytes
            .saturating_add(COMMANDS_SLACK as u64);
        let (parts, body) = req.into_parts();
        // (a) Declared size, before reading any bytes.
        let declared = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        if declared.is_some_and(|n| n > limit) {
            tracing::info!(user_id = %log_id(user), "push too large (declared Content-Length)");
            return too_big(&branch_ref);
        }
        let gzip = match parts
            .headers
            .get(header::CONTENT_ENCODING)
            .map(|v| v.to_str().unwrap_or("?").trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("") | Some("identity") => false,
            Some("gzip") | Some("x-gzip") => true,
            Some(_) => return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request"),
        };
        if preflight_only {
            // Git's pre-flight request, admitted without a permit: read in memory (at most
            // 4 bytes), no working directory and no git process (#81).
            return preflight(user, body, gzip).await;
        }
        // (b) Write permission, before reading the body: rules at the tip last read (already
        // in memory: the identity's name was resolved from them, `App::person`). It only sizes
        // the body read; the push itself is checked at a tip read afterwards (step 2).
        let (person, may_write) = match app.may_write_somewhere(s, identity).await {
            Ok(w) => w,
            Err(r) => return r,
        };
        let audit_refused = |code: Code, (operation, default_branch)| {
            audit::Write {
                operation,
                result: "refused",
                tenant: &s.tenant,
                identity,
                person: person.as_deref(),
                default_branch,
                head_before: None,
                head_after: None,
                refusals: vec![code],
            }
            .record()
        };
        let work = match Work::new(&app.gw.cfg.state_dir, upstream_secret(s)).await {
            Ok(w) => w,
            Err(_e) => {
                tracing::error!(user_id = %log_id(user), error_kind = "push_setup_failed", "push failed");
                return bad_gateway();
            }
        };
        let facet_reader_guard = match app.gw.facets.acquire_reader_guard(&s.cache_key()).await {
            Ok(guard) => guard,
            Err(_) => {
                tracing::error!(user_id = %log_id(user), error_kind = "push_reader_guard_failed", "push failed");
                return bad_gateway();
            }
        };
        let mut work = work;
        work.set_reader_guard(facet_reader_guard);
        let cap = if may_write {
            limit
        } else {
            limit.min(NO_WRITE_BODY_CAP)
        };
        // Refused while the body is still being received: the audited target is the one named by
        // the ref command, at the start of the part already received.
        let refuse_no_write = |received: &Path, gzip: bool| {
            let target = received_target(received, gzip);
            audit_refused(
                Code::Unauthorized,
                target.map_or(("push", None), |name| {
                    audited(&name, s.tenant.default_branch())
                }),
            );
            text(
                StatusCode::FORBIDDEN,
                &Refusal::new(&branch_ref, Code::Unauthorized).line(),
            )
        };
        let raw_path = work.dir.join("incoming");
        let read = telemetry::timed(
            Phase::RequestBody,
            read_body_to_file(body, &raw_path, cap),
            |r| match r {
                Ok(()) => PhaseOutcome::Ok,
                Err(_) => PhaseOutcome::Refused,
            },
        )
        .await;
        // Git starts its keepalive clock once the pushed data is received (`receive.keepAlive`).
        let body_done = Instant::now();
        match read {
            Ok(()) => {}
            Err(BodyError::TooBig) if !may_write => {
                tracing::info!(user_id = %log_id(user), "push refused: no write permission (body not read)");
                return refuse_no_write(&raw_path, gzip);
            }
            Err(BodyError::TooBig) => {
                tracing::info!(user_id = %log_id(user), "push too large");
                return too_big(&branch_ref);
            }
            Err(BodyError::Io(_e)) => {
                tracing::info!(user_id = %log_id(user), error_kind = "push_interrupted", "push interrupted");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        }
        let plain_path = if gzip {
            let plain = work.dir.join("incoming.plain");
            let (src, dst) = (raw_path.clone(), plain.clone());
            match tokio::task::spawn_blocking(move || gunzip_file(&src, &dst, cap)).await {
                Ok(Ok(())) => {}
                Ok(Err(BodyError::TooBig)) if !may_write => return refuse_no_write(&plain, false),
                Ok(Err(BodyError::TooBig)) => return too_big(&branch_ref),
                Ok(Err(BodyError::Io(_e))) => {
                    tracing::info!(user_id = %log_id(user), error_kind = "push_unreadable", "unreadable push");
                    return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
                }
                Err(_e) => {
                    tracing::error!(user_id = %log_id(user), error_kind = "decompression_failed", "decompression failed");
                    return bad_gateway();
                }
            }
            let _ = std::fs::remove_file(&raw_path);
            plain
        } else {
            raw_path
        };
        let total = match std::fs::metadata(&plain_path) {
            Ok(m) => m.len(),
            Err(_e) => {
                tracing::error!(user_id = %log_id(user), error_kind = "push_body_unreadable", "push body unreadable");
                return bad_gateway();
            }
        };
        let head_bytes = match read_head(&plain_path, COMMANDS_SLACK) {
            Ok(b) => b,
            Err(_e) => {
                tracing::error!(user_id = %log_id(user), error_kind = "push_body_unreadable", "push body unreadable");
                return bad_gateway();
            }
        };
        if head_bytes.as_slice() == b"0000" && total == 4 {
            // Git pre-flight probe sent without a declared length: checks access only.
            return preflight_ok();
        }
        let request = match pktline::parse_receive_request(&head_bytes) {
            Ok(r) => r,
            Err(_e) => {
                tracing::info!(user_id = %log_id(user), error_kind = "push_unreadable", "unreadable push");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        };
        let offset = (head_bytes.len() - request.pack.len()) as u64;
        let pack = PackFile {
            path: plain_path,
            offset,
            len: total - offset,
        };
        let outcome = Outcome {
            sideband: request.has_cap("side-band-64k"),
            report: request.has_cap("report-status"),
            refs: request
                .commands
                .iter()
                .map(|c| {
                    if c.name.chars().any(char::is_control) {
                        branch_ref.clone()
                    } else {
                        c.name.clone()
                    }
                })
                .collect(),
        };
        // Namespace and cardinality are checked before any pack is indexed or
        // upstream state is consulted. The branch name itself is already client supplied, while
        // no hidden OID, path, or rule detail is used in these refusals.
        let command = request.commands[0].clone();
        let is_default = command.name == branch_ref;
        let refuse = |refusal: Refusal| {
            audit_refused(
                refusal.code,
                audited(&command.name, s.tenant.default_branch()),
            );
            outcome.respond(&[refusal])
        };
        if request.push_options
            || request.commands.len() != 1
            || (command_branch(&command.name).is_none()
                && tags::command_tag(&command.name).is_none())
        {
            return refuse(Refusal::new(&outcome.refs[0], Code::Branch));
        }
        if pack.len > app.gw.cfg.max_push_bytes {
            return refuse(Refusal::new(&command.name, Code::PushTooLarge));
        }
        let shallow_oids = request.shallow_oids;
        if is_default && (command.is_delete() || command.old == ZERO_ID) {
            return refuse(Refusal::with(
                &command.name,
                Code::Branch,
                "the default branch only accepts fast-forward updates",
            ));
        }
        // Count only a push whose body and command have passed the cheap checks above. The
        // admission check was deliberately non-recording, so a saturated permit or malformed
        // body cannot consume the identity's minute quota. A concurrent push may win the race
        // between the check and this recording step, in which case this push is refused before
        // any upstream write and the permit is released with the response.
        if let Some(key) = rate_key {
            if let Err(_wait) = app.limits.allow_push(&key) {
                tracing::info!(user_id = %log_id(user), "push refused: rate limit");
                return refuse(Refusal::with(&branch_ref, Code::RateLimit, TOO_MANY));
            }
        }
        let keepalive = if outcome.sideband {
            app.gw.cfg.push_keepalive()
        } else {
            None
        };
        let Some(every) = keepalive else {
            // No keepalive (not negotiated, or disabled): the response is built at the end.
            return app
                .process(s, user, identity, &command, &shallow_oids, work, &pack)
                .await
                .response(&outcome);
        };
        // The processing runs in its own task. If this response is dropped (client gone,
        // shutdown deadline) before the upstream write starts, the task is aborted: the same
        // cancellation as a handler dropped before (#85). Once the write has started, it runs to
        // its outcome, which is logged ([`PushTask`]).
        let app = Arc::clone(app);
        let who = user.to_string();
        let caller = identity.clone();
        let tenant = s.tenant.id.to_string();
        let mut task = PushTask::spawn_in(
            &tenant,
            telemetry::carry().scope(async move {
                // Held until the result is known, as when the handler built the whole response.
                let _permit = permit;
                let s = session;
                app.process(&s, &who, &caller, &command, &shallow_oids, work, &pack)
                    .await
            }),
        );
        tokio::select! {
            biased;
            done = &mut task => return done.response(&outcome),
            _ = tokio::time::sleep_until((body_done + every).into()) => {}
        }
        tracing::info!(user_id = %log_id(user), "push: processing longer than the keepalive interval, response started");
        Streamed::response(task, every, outcome, received)
    }

    /// Validation and write ([`App::run_push`]), timed as `push.run`, with its log line and audit
    /// event; the result as a [`Finished`], rendered by the caller as a whole response or after
    /// keepalive packets.
    #[allow(clippy::too_many_arguments)]
    async fn process(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        command: &pktline::RefCommand,
        shallow_oids: &[String],
        work: Work,
        pack: &PackFile,
    ) -> Finished {
        self.record_push(&s.cache_key());
        let seen = Seen::default();
        let run: Pin<Box<dyn Future<Output = Result<Verdict>> + Send + '_>> =
            if tags::command_tag(&command.name).is_some() {
                Box::pin(self.run_tag_push(s, user, identity, command, work, pack, &seen))
            } else {
                Box::pin(self.run_push(s, user, identity, command, shallow_oids, work, pack, &seen))
            };
        let pushed = telemetry::timed(Phase::PushRun, CatchPanic(run), |r| match r {
            Ok(Ok(Verdict::Accepted { .. })) => PhaseOutcome::Ok,
            Ok(Ok(Verdict::Refused(_))) => PhaseOutcome::Refused,
            // Write attempted, outcome not established (#83): a failure, never a refusal.
            Ok(Ok(Verdict::Unknown)) => PhaseOutcome::Error,
            Ok(Ok(Verdict::Http(resp))) => PhaseOutcome::of_status(resp.status()),
            Ok(Err(_)) => PhaseOutcome::Error,
            // A panic is a failure too (#85): recorded, then carried on to the caller
            // ([`PushTask`] logs it), without running the panic hook a second time.
            Err(_) => PhaseOutcome::Error,
        })
        .await;
        let pushed = pushed.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        let verdict = match &pushed {
            Ok(Verdict::Accepted { tip, .. }) => Some(("accepted", Some(tip.as_str()), vec![])),
            Ok(Verdict::Refused(r)) => Some(("refused", None, r.iter().map(|r| r.code).collect())),
            Ok(Verdict::Unknown) => Some(("unknown", None, vec![])),
            Ok(Verdict::Http(_)) | Err(_) => None,
        };
        if let Some((result, head_after, refusals)) = verdict {
            let (operation, default_branch) = audited(&command.name, s.tenant.default_branch());
            audit::Write {
                operation,
                result,
                tenant: &s.tenant,
                identity,
                person: seen.person.get().map(String::as_str),
                default_branch,
                head_before: seen.head.get().map(String::as_str),
                head_after,
                refusals,
            }
            .record();
        }
        match pushed {
            Ok(Verdict::Accepted {
                note, recorded_as, ..
            }) => {
                tracing::info!(
                    user_id = %log_id(user), author_rewritten = recorded_as.is_some(),
                    "push accepted"
                );
                let mut messages: Vec<String> = recorded_as
                    .map(|identity| match tags::command_tag(&command.name) {
                        Some(tag) => author::rewritten_tagger_warning(&identity, tag),
                        None => author::rewritten_warning(&identity),
                    })
                    .into_iter()
                    .chain(note.map(str::to_string))
                    .collect();
                if let Some(notice) = self.envelope_notice(&s.tenant).await {
                    messages.push(notice);
                }
                Finished::Report {
                    messages,
                    status: Ok(()),
                }
            }
            Ok(Verdict::Unknown) => {
                tracing::warn!(user_id = %log_id(user), error_kind = "push_outcome_unknown", "push outcome unknown");
                let mut finished = Finished::unknown(
                    command_outcome_unknown(&command.name)
                        .unwrap_or_else(|| outcome_unknown(s.tenant.default_branch())),
                );
                if let Finished::Report { messages, .. } = &mut finished {
                    if let Some(notice) = self.envelope_notice(&s.tenant).await {
                        messages.push(notice);
                    }
                }
                finished
            }
            Ok(Verdict::Refused(r)) => {
                tracing::info!(user_id = %log_id(user), refusal_count = r.len(), "push refused");
                let mut finished = Finished::refused(&r);
                if let Finished::Report { messages, .. } = &mut finished {
                    if let Some(notice) = self.envelope_notice(&s.tenant).await {
                        messages.push(notice);
                    }
                }
                finished
            }
            Ok(Verdict::Http(resp)) => Finished::http(resp).await,
            Err(e) => {
                // Only the fixed step name: the error text may carry paths or upstream output.
                tracing::error!(user_id = %log_id(user), error_kind = "push_failed", step = failed_step(&e), "push failed");
                Finished::http(bad_gateway()).await
            }
        }
    }

    /// Directory name and pre-body sizing only. Authorization is repeated on a fresh snapshot
    /// under the lock.
    async fn may_write_somewhere(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
    ) -> Result<(Option<String>, bool), Response<Body>> {
        let repo = s.cache_key();
        let default_branch = s.tenant.default_branch();
        let snapshot = self
            .last_branches
            .lock()
            .unwrap()
            .get(&repo)
            .map(|(snapshot, _)| snapshot);
        let default_head = match snapshot
            .as_ref()
            .and_then(|snap| snap.default_head(default_branch))
            .map(str::to_string)
            .or_else(|| self.known_head(s))
        {
            Some(head) => head,
            None => self.current_head(s).await?,
        };
        let default_acl = match self.gw.policy.rules_at(s, &default_head).await {
            Ok(acl) => acl,
            Err(e) => return Err(self.rules_failure(s, &identity.person, &e).await),
        };
        let person = Self::resolve_name(&default_acl, identity).ok();
        let may_write = person
            .as_deref()
            .is_some_and(|person| default_acl.may_write_somewhere(person));
        Ok((person, may_write))
    }

    /// Wait for the repository write lock. The body and pack have already been read at this point:
    /// only the expensive repository-critical section is queued, and the lock is shared with
    /// reference maintenance.
    async fn queue_for_write(
        &self,
        s: &RepoSession,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, Verdict> {
        let queue_started = Instant::now();
        let queued = tokio::time::timeout(
            Duration::from_secs(self.gw.cfg.limits.push_queue_secs),
            self.gw.policy.push_lock(s).lock_owned(),
        )
        .await;
        let queue_wait_ms = queue_started.elapsed().as_millis() as u64;
        match queued {
            Ok(guard) => {
                tracing::debug!(queue_wait_ms, "push acquired repository write lock");
                Ok(guard)
            }
            Err(_) => {
                tracing::info!(
                    error_kind = "push_queue_timeout",
                    queue_wait_ms,
                    "push refused: repository write queue timeout"
                );
                Err(Verdict::Http(retry_later(
                    StatusCode::SERVICE_UNAVAILABLE,
                    TOO_MANY_QUEUED,
                    30,
                )))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_push(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        cmd: &pktline::RefCommand,
        shallow_oids: &[String],
        work: Work,
        pack: &PackFile,
        seen: &Seen,
    ) -> Result<Verdict> {
        let app = self;
        let branch_ref = cmd.name.clone();
        let queue_started = Instant::now();
        let _write_guard = match app.queue_for_write(s).await {
            Ok(guard) => guard,
            Err(busy) => return Ok(busy),
        };
        let queue_wait_ms = queue_started.elapsed().as_millis() as u64;
        let refuse = |code: Code| {
            Ok(Verdict::Refused(vec![Refusal::new(
                branch_ref.clone(),
                code,
            )]))
        };

        let check_started = Instant::now();
        // The branch snapshot is read under the same repository lock as the eventual write, so unrelated
        // branches do not share a false lease.
        let target_branch = command_branch(&cmd.name).context("validated branch command")?;
        let snapshot = match app.gw.policy.branches_locked(s).await {
            Ok(snapshot) => snapshot,
            Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
        };
        let max_branches = app.gw.cfg.max_branches;
        if snapshot.heads.len() > max_branches {
            tracing::error!(
                branches = snapshot.heads.len(),
                branches_limit = max_branches,
                error_kind = "branches_ceiling",
                "ALERT branches ceiling"
            );
            return Ok(Verdict::Http(unavailable()));
        }
        let policy = match app.resolve_main_policy(s, identity, &snapshot).await {
            Ok(Some(policy)) => policy,
            Ok(None) => return refuse(Code::Unauthorized),
            Err(response) => return Ok(Verdict::Http(response)),
        };
        let _ = seen.person.set(policy.person.clone());
        let default = s.tenant.default_branch();
        let is_main = target_branch == default;
        let creating = cmd.old == ZERO_ID && !cmd.is_delete();
        let branch_user = &policy.person;
        let acl = &policy.acl;
        if !is_main && !acl.may_write_somewhere(branch_user) {
            return refuse(Code::Unauthorized);
        }
        if creating {
            if let Some(denied) = app.limit_ref_creation(s, identity, &cmd.name, "branch") {
                return Ok(denied);
            }
        }
        let views = match app
            .visible_branch_views(s, identity, &snapshot, &policy)
            .await
        {
            Ok(views) => views,
            Err(response) => return Ok(Verdict::Http(response)),
        };
        let main = views.iter().find(|view| view.branch == default);
        let current = views.iter().find(|view| view.branch == target_branch);
        let head = if creating {
            ZERO_ID.to_string()
        } else {
            let Some(view) = current else {
                return refuse(Code::Unauthorized);
            };
            if cmd.old != view.tip {
                return refuse(Code::FastForward);
            }
            view.head.clone()
        };
        let _ = seen.head.set(head.clone());
        let facets_path = app
            .gw
            .facets
            .facets_repo_path(&s.cache_key())
            .await
            .map_err(|e| {
                crate::proxy::log_engine_failure(Some(identity), "facets_path", &e);
                anyhow::anyhow!(e.to_string())
            })
            .context(PushStep("facets_path"))?;
        // Never install this alternate in the incoming pack repository (SEC-03).
        let replay = Work::new(&app.gw.cfg.state_dir, upstream_secret(s))
            .await
            .context(PushStep("replay_setup"))?;
        replay
            .borrow_objects_from_path(&facets_path.join("objects"))
            .context(PushStep("replay_setup"))?;
        if cmd.is_delete() {
            if !shallow_oids.is_empty() || pack.len != 0 || is_main {
                return refuse(Code::Branch);
            }
            if !acl.is_admin(branch_user)
                && !replay
                    .can_remove_range(&policy, &head, None)
                    .await
                    .unwrap_or(false)
            {
                return refuse(Code::Unauthorized);
            }
        }
        let mut rewrite = false;
        let mut replay_parent = head.clone();
        let mut pushed = Vec::new();
        // Leading pushed commits that another branch visible to the caller already contains.
        let mut published = 0;
        if !cmd.is_delete() {
            // Import the union once. Git may omit objects reachable from any advertised tip
            // when sending a thin pack, including a rewrite rebased onto a new main.
            let tips = views
                .iter()
                .map(|v| v.tip.as_str())
                .collect::<std::collections::BTreeSet<_>>();
            work.import_facet_commits(&facets_path, &tips)
                .await
                .context(PushStep("import_view"))?;
            let invalid_range = || {
                if creating {
                    create_refusal(&cmd.name)
                } else {
                    Verdict::Refused(vec![Refusal::new(&cmd.name, Code::FastForward)])
                }
            };
            if (pack.len > 0
                && work
                    .index_pack(pack, app.gw.cfg.max_push_bytes)
                    .await
                    .is_err())
                || work.object_type(&cmd.new).await.as_deref() != Some("commit")
                || !work
                    .is_complete(&cmd.new, (!creating).then_some(cmd.old.as_str()))
                    .await?
            {
                if !is_main {
                    return Ok(invalid_range());
                }
                return Ok(Verdict::Refused(vec![Refusal::with(
                    &cmd.name,
                    Code::Format,
                    BAD_PACK,
                )]));
            }
            rewrite = !creating && !work.is_ancestor(&cmd.old, &cmd.new).await?;
            if rewrite && (is_main || !shallow_oids.is_empty()) {
                return refuse(Code::FastForward);
            }
            let mut list = vec![
                "rev-list",
                "--reverse",
                "--topo-order",
                "--parents",
                &cmd.new,
                "--not",
            ];
            if creating || rewrite {
                list.extend(tips.iter().copied());
            } else {
                list.push(&cmd.old);
            }
            let listing = work.run(&list).await?;
            let mut commits = Vec::new();
            for line in listing.lines() {
                let mut ids = line.split_whitespace();
                let id = ids.next().context("missing commit")?;
                let parent = ids.next();
                if parent.is_none() || ids.next().is_some() {
                    if creating || rewrite {
                        return Ok(invalid_range());
                    }
                    return refuse(Code::Merge);
                }
                commits.push((id.to_string(), parent.map(str::to_owned)));
            }
            let Some(base) = commits.first().and_then(|(_, parent)| parent.as_deref()) else {
                return Ok(invalid_range());
            };
            if !validate_linear_chain(base, &cmd.new, &commits, shallow_oids) {
                return Ok(invalid_range());
            }
            if creating {
                // Branches that differ only in hidden paths share one visible tip. Main wins, so
                // that a branch the caller cannot tell from main never blocks a creation from it.
                let source = match main.filter(|main| main.tip == base) {
                    Some(main) => main,
                    None => {
                        let mut sources = views.iter().filter(|v| v.tip == base);
                        let Some(source) = sources.next() else {
                            return Ok(invalid_range());
                        };
                        // Aliases of the same upstream vertex are safe. Distinct private trees
                        // collapsed to the same visible tip cannot be told apart by the client.
                        if sources.any(|other| other.head != source.head) {
                            return Ok(invalid_range());
                        }
                        source
                    }
                };
                replay_parent = source.head.clone();
            } else if rewrite {
                let Some(main) = main else {
                    return refuse(Code::FastForward);
                };
                if !replay
                    .can_remove_range(&policy, &head, Some((&main.tip, &cmd.old)))
                    .await
                    .unwrap_or(false)
                    || !work.is_ancestor(base, &main.tip).await.unwrap_or(false)
                {
                    return refuse(Code::FastForward);
                }
                replay_parent = if base == main.tip {
                    // Include invisible advances at the current main tip.
                    policy.main_head.clone()
                } else {
                    let Some(periods) = &policy.periods else {
                        return refuse(Code::FastForward);
                    };
                    let key = FacetKey {
                        repo: s.cache_key(),
                        filter_hash: periods.filter_hash,
                    };
                    let Ok(Some(mapped)) = app
                        .gw
                        .facets
                        .read_f2m(&key, Oid::from_hex(base).map_err(anyhow::Error::msg)?)
                        .await
                    else {
                        return refuse(Code::FastForward);
                    };
                    let mapped = mapped.to_string();
                    if !replay
                        .is_ancestor(&mapped, &policy.main_head)
                        .await
                        .unwrap_or(false)
                    {
                        return refuse(Code::FastForward);
                    }
                    mapped
                };
            } else if base != cmd.old {
                return refuse(Code::FastForward);
            } else if tips.len() > 1 {
                // Fast-forwarding a branch to another one adds no commit of the caller: what is
                // already upstream keeps its author and its id. The chain is linear, so these
                // commits come first.
                let mut list = vec!["rev-list", "--count", &cmd.new, "--not"];
                list.extend(tips.iter().copied());
                let new: usize = work.run(&list).await?.trim().parse()?;
                published = commits.len().saturating_sub(new);
            }

            for (id, parent) in &commits {
                pushed.push(PushCommit {
                    id: id.clone(),
                    changes: work.changes(parent.as_deref(), id).await?,
                });
            }
            let paths = match app.gw.policy.all_paths_at(s, &replay_parent).await {
                Ok(paths) => paths,
                Err(e) => {
                    return Ok(Verdict::Http(
                        app.rules_failure_scoped(s, user, &e, is_main).await,
                    ))
                }
            };
            let rights = match app.gw.policy.rights_files_at(s, &policy.main_head).await {
                Ok(files) => files,
                Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
            };
            let ctx = PushContext {
                user: branch_user,
                base: acl,
                base_rights: &rights,
                upstream_paths: &paths,
                max_file_bytes: app.gw.cfg.max_file_bytes,
            };
            // Links of the whole tree the push applies to, including those the caller is not
            // shown: they can neither be overwritten nor told apart from a missing path.
            let links = replay
                .upstream_links(&replay_parent)
                .await
                .context(PushStep("upstream_links"))?;
            let refusals = if is_main {
                check_push_with_links(&ctx, &pushed, Some(&links))
            } else {
                let main_paths = if policy.main_head == replay_parent {
                    &paths
                } else {
                    &match app.gw.policy.all_paths_at(s, &policy.main_head).await {
                        Ok(paths) => paths,
                        Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
                    }
                };
                let names = work
                    .run(&["ls-tree", "-r", "-z", "--name-only", base])
                    .await?;
                let visible = names.split_terminator('\0').collect();
                check_branch_push_with_links(
                    &ctx,
                    &pushed,
                    &cmd.name,
                    main_paths,
                    &visible,
                    Some(&links),
                )
            };
            if !refusals.is_empty() {
                if rewrite && !refusals.iter().any(|r| r.code == Code::Branch) {
                    return refuse(Code::FastForward);
                }
                return Ok(Verdict::Refused(refusals));
            }
            // These two create-only signals are available only after validating the exact
            // source and authorizing every proposed commit under the lock.
            if creating {
                if snapshot.heads.contains_key(target_branch) {
                    return Ok(create_refusal(&cmd.name));
                }
                if snapshot.heads.len() >= max_branches {
                    return Ok(Verdict::Refused(vec![Refusal::with(
                        &cmd.name,
                        Code::Branch,
                        "branch limit reached",
                    )]));
                }
            }
        }

        // Replay onto the full source in a second repo (SEC-03).
        // Every replayed object must exist in the caller's view or in the incoming pack.
        let replayed: Vec<&str> = pushed
            .iter()
            .flat_map(|c| &c.changes)
            .filter_map(|c| c.new.as_ref())
            .filter(|e| e.mode != MODE_GITLINK)
            .map(|e| e.oid.as_str())
            .collect();
        if !work.all_present(&replayed).await? {
            bail!("replayed object missing from push repo: nothing written");
        }
        let check_ms = check_started.elapsed().as_millis() as u64;
        replay.borrow_objects_of(&work)?;
        // Keep the first repo alive: the second borrows its objects.
        let _first = work;
        let work = replay;
        // Both managed and reference-backed sessions write directly to the real upstream.
        let direct_upstream = app.gw.policy.upstream_url(s);
        let direct_write = direct_upstream.is_some();
        let write_upstream = git_url(direct_upstream.as_deref().unwrap_or(&s.repo_url()));
        let replay_started = Instant::now();
        let author = author::canonical_identity(branch_user, identity.email.as_deref());
        let Replayed {
            tip,
            view_tip,
            author_rewritten,
        } = if cmd.is_delete() {
            Replayed {
                tip: ZERO_ID.to_string(),
                view_tip: ZERO_ID.to_string(),
                author_rewritten: false,
            }
        } else {
            telemetry::timed(
                Phase::PushReplay,
                work.replay_on(&replay_parent, &pushed, published, &author),
                |r| {
                    if r.is_ok() {
                        PhaseOutcome::Ok
                    } else {
                        PhaseOutcome::Error
                    }
                },
            )
            .await
            .context(PushStep("replay"))?
        };
        let recorded_as = author_rewritten.then_some(author);
        let replay_ms = replay_started.elapsed().as_millis() as u64;
        // Branch provenance is durable and fail-closed. It must be recorded before any upstream write.
        let mut unmerged_commits = Vec::<String>::new();
        let mut unmerged_commits_truncated = false;
        let mut inserted_provenance = Vec::<String>::new();
        if !is_main && !cmd.is_delete() {
            let range = format!("{replay_parent}..{tip}");
            let provenance = work.output(&["rev-list", &range]).await?;
            if !provenance.status.success() {
                return Ok(Verdict::Http(unavailable()));
            }
            let commits: Vec<String> = String::from_utf8_lossy(&provenance.stdout)
                .lines()
                .map(str::trim)
                .filter(|sha| is_commit_id(sha))
                .map(str::to_string)
                .collect();
            let unmerged_range = format!("{}..{tip}", policy.main_head);
            let unmerged = work
                .output(&["rev-list", "--max-count=513", &unmerged_range])
                .await?;
            if unmerged.status.success() {
                let mut list: Vec<String> = String::from_utf8_lossy(&unmerged.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|sha| is_commit_id(sha))
                    .map(str::to_string)
                    .collect();
                if list.len() > 512 {
                    list.truncate(512);
                    unmerged_commits_truncated = true;
                }
                unmerged_commits = list;
            } else {
                unmerged_commits = commits.iter().take(512).cloned().collect();
                unmerged_commits_truncated = commits.len() > 512;
            }
            match app
                .gw
                .tenants
                .record_branch_pushers(&s.tenant, identity, &commits, branch_user)
                .await
            {
                Ok(inserted) => inserted_provenance = inserted,
                Err(_) => {
                    tracing::warn!(
                        error_kind = "ci_branch_provenance_unavailable",
                        "branch push refused before upstream write"
                    );
                    return Ok(Verdict::Http(unavailable()));
                }
            }
        }
        let target = format!("{}:{}", if cmd.is_delete() { "" } else { &tip }, cmd.name);
        // Re-read the authoritative default-branch head immediately before the upstream write.
        // The admission snapshot may have become stale while the pack was being validated.
        if is_main {
            let live_main = match app.current_head(s).await {
                Ok(head) => head,
                Err(response) => return Ok(Verdict::Http(response)),
            };
            if live_main != head {
                return refuse(Code::FastForward);
            }
        }
        // Condition Git's ref update on `refs/heads/<branch> == H` (catching both prior rollbacks
        // and advances before sending any packfile). Still confirm via read-back below: `(stale
        // info)` settles conflicts cleanly, while a positive read-back (`Tip`/`Descendant`) still
        // accepts if the exact same commit landed concurrently.
        let lease_arg = force_with_lease(target_branch, if creating { "" } else { &head });
        // Full output kept for the decision (#83) and debug logs, never sent to the client. A
        // failed or interrupted call (timeout, upstream gone) is a write attempt too: the upstream
        // may have applied it. `--porcelain`: one machine-readable status line per ref.
        // From here, a streamed push runs to its outcome even if its client leaves (#85); a push
        // whose response was dropped just before stops here, nothing written: its task is being
        // aborted, which takes effect at this await (nothing recorded, as for any cancellation).
        if !write_starting() {
            app.rollback_inserted_provenance(s, identity, &inserted_provenance, branch_user)
                .await;
            tracing::info!(user_id = %log_id(user), "push cancelled before the upstream write: nothing written");
            return std::future::pending().await;
        }
        if !is_main {
            // Git Smart HTTP cannot atomically assert an unchanged `main` refspec on hosted
            // upstreams. Re-read it immediately before the write to narrow that conditional M4
            // window. The lease below still protects the pushed branch itself.
            let fresh_main = match app.gw.policy.branches_only(s).await {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    app.rollback_inserted_provenance(
                        s,
                        identity,
                        &inserted_provenance,
                        branch_user,
                    )
                    .await;
                    return Ok(Verdict::Http(app.rules_failure(s, user, &error).await));
                }
            };
            if fresh_main.heads.get(default) != Some(&policy.main_head) {
                app.rollback_inserted_provenance(s, identity, &inserted_provenance, branch_user)
                    .await;
                return refuse(Code::FastForward);
            }
        }
        let write_started = Instant::now();
        let push_args = [
            "push",
            "--porcelain",
            "--no-verify",
            &lease_arg,
            &write_upstream,
            &target,
        ];
        let write = match if direct_write {
            work.output_with_auth(&push_args, upstream_secret(s)).await
        } else {
            work.output(&push_args).await
        } {
            Ok(o) => WriteCall::new(
                direct_write,
                o.status.success(),
                &String::from_utf8_lossy(&o.stdout),
                &String::from_utf8_lossy(&o.stderr),
                target_branch,
            ),
            Err(_e) => {
                tracing::warn!(user_id = %log_id(user), error_kind = "upstream_write_failed", "write call to upstream failed");
                tracing::debug!(
                    error_kind = "upstream_write_failed",
                    "write call output suppressed"
                );
                WriteCall::failed()
            }
        };
        let write_ms = write_started.elapsed().as_millis() as u64;
        if !write.ok && !write.stderr.is_empty() {
            // At warn level, only HTTP status codes reported by upstream: the upstream response body
            // is free-form text (T-FUITE-04, SEC-25).
            tracing::warn!(user_id = %log_id(user), answered = write.refusal.is_some(), "write rejected by upstream: {}", upstream_summary(&write.stderr));
        }

        // The upstream decides (#83): read its tip back, whatever the write call returned.
        let read = || async {
            let snapshot = app
                .gw
                .policy
                .branches_only(s)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            Ok(snapshot
                .heads
                .get(target_branch)
                .cloned()
                .unwrap_or_else(|| ZERO_ID.to_string()))
        };
        let sync_cause = if write.ok { "push" } else { "refusal" };
        let fetch_refspec = format!("+refs/heads/{target_branch}:refs/heads/after");
        let rejected = write.lease_conflict || write.refusal.is_some();
        let relate = |g: String| {
            let (work, policy, head, tip, write_upstream, fetch_refspec) = (
                &work,
                &app.gw.policy,
                head.as_str(),
                tip.as_str(),
                write_upstream.as_str(),
                fetch_refspec.as_str(),
            );
            async move {
                if cmd.is_delete() || g == ZERO_ID {
                    // A different live head cannot confirm deletion. Concurrent recreation
                    // or removal after an apparently successful write remains uncertain.
                    return Ok(if rejected {
                        Observed::Moved
                    } else {
                        Observed::Unknown
                    });
                }
                let observed = relate_read_back_tip_mode(
                    work,
                    policy,
                    s,
                    &g,
                    head,
                    tip,
                    write_upstream,
                    direct_write,
                    fetch_refspec,
                    sync_cause,
                    rewrite || creating,
                    is_main,
                )
                .await?;
                // A different lineage alone cannot rule out a successful feature
                // write followed by another ref change.
                if !is_main && !rejected && observed == Observed::Moved {
                    return Ok(Observed::Unknown);
                }
                Ok(observed)
            }
        };
        let read_back_started = Instant::now();
        let done = conclude(
            &write,
            read,
            relate,
            &head,
            &tip,
            &s.tenant.id,
            READ_BACK_BUDGET,
        )
        .await;
        let read_back_ms = read_back_started.elapsed().as_millis() as u64;
        tracing::info!(
            outcome = ?done.outcome,
            queue_wait_ms,
            check_ms,
            replay_ms,
            write_ms,
            read_back_ms,
            bytes_sent = pack.len,
            "push outcome"
        );
        evict_refused_token(&write, done.outcome, &s.tenant.id, &s.tenant.repo, || {
            app.gw.tenants.upstream_denied(&s.tenant)
        })
        .await;
        match done.outcome {
            PushOutcome::Accepted => {
                if !write.ok {
                    tracing::warn!(
                        user_id = %log_id(user), error_kind = "upstream_readback_mismatch",
                        "write call failed but the upstream tip contains the replayed commit: push accepted"
                    );
                }
                if done.seen == Observed::Descendant {
                    tracing::info!(user_id = %log_id(user), "replayed commit already below a newer upstream tip");
                }
                let changed_paths: Vec<String> = pushed
                    .iter()
                    .flat_map(|c| c.changes.iter().map(|change| change.path.clone()))
                    .collect();
                let notify = ci_push_notification(
                    s,
                    identity,
                    target_branch,
                    &tip,
                    changed_paths,
                    unmerged_commits,
                    unmerged_commits_truncated,
                );
                let refreshed = match app.gw.policy.branches_locked(s).await {
                    Ok(snapshot) => {
                        app.remember_branches(s, snapshot.clone());
                        Some(snapshot)
                    }
                    Err(_) => {
                        if is_main {
                            app.mark_rules_unavailable();
                        }
                        tracing::warn!(
                            error_kind = "sync_unavailable",
                            "post-write synchronization unavailable"
                        );
                        None
                    }
                };
                if !is_main {
                    // Synchronization atomically replaces upstream refs and prunes deleted
                    // facets. Never publish branch-local policy or move main's watermark.
                    let mut note = None;
                    if let Some(snapshot) = refreshed {
                        if !cmd.is_delete() && snapshot.heads.get(target_branch) == Some(&tip) {
                            if let Ok(Some(fresh)) =
                                app.resolve_main_policy(s, identity, &snapshot).await
                            {
                                note = app
                                    .view_check(
                                        s,
                                        identity,
                                        branch_user,
                                        &tip,
                                        &view_tip,
                                        target_branch,
                                        fresh.main_head != policy.main_head,
                                        &fresh,
                                    )
                                    .await;
                            }
                        }
                    }
                    app.release_write_guard_and_notify_ci(
                        _write_guard,
                        &s.tenant,
                        identity,
                        notify,
                    )
                    .await;
                    return Ok(Verdict::Accepted {
                        tip,
                        note,
                        recorded_as,
                    });
                }
                // Synchronize and publish while the push lock is still held. Readers must never
                // observe a new upstream head with an old policy snapshot. Fan-out is deferred
                // until after the lock is released.
                let mut fanout_targets = Vec::new();
                let mut projected_key = None;
                if let Some(after) = done.after.as_deref() {
                    if let Ok(remote_head) = Oid::from_hex(after) {
                        let _ = app.gw.policy.sync_head(s, after, "push_post_write").await;
                        let perms_changed = app
                            .gw
                            .policy
                            .permissions_changed(s, &head, after)
                            .await
                            .unwrap_or(true);
                        let publication = Instant::now();
                        let registered_before = app
                            .gw
                            .facets
                            .registered_facets(&s.cache_key())
                            .await
                            .unwrap_or_default();
                        if perms_changed {
                            for (key, branch) in &registered_before {
                                if branch == target_branch {
                                    let _ = app
                                        .gw
                                        .facets
                                        .arm_branch_revocation_fence(
                                            key,
                                            target_branch,
                                            remote_head,
                                        )
                                        .await;
                                }
                            }
                        }
                        if let Ok(Some(native)) =
                            app.gw.policy.view_native_at(s, after, branch_user).await
                        {
                            if let Ok(periods) =
                                gitfacet_engine::periods_codec::from_native_view_checked(
                                    &native,
                                    |commit| Oid::from_hex(commit).ok(),
                                )
                            {
                                if !periods.rules.is_empty() {
                                    let key = FacetKey {
                                        repo: s.cache_key(),
                                        filter_hash: periods.filter_hash,
                                    };
                                    if app
                                        .gw
                                        .facets
                                        .project_facet(ProjectRequest {
                                            key: key.clone(),
                                            branch: target_branch.to_string(),
                                            target_head: remote_head,
                                            periods,
                                            checkpoint: None,
                                            mode: ProjectionMode::Incremental,
                                        })
                                        .await
                                        .is_ok_and(|outcome| outcome.upstream_tip == remote_head)
                                    {
                                        projected_key = Some(key.clone());
                                        let _ = app
                                            .gw
                                            .facets
                                            .clear_branch_revocation_fence(&key, target_branch)
                                            .await;
                                    }
                                }
                            }
                        }
                        let registered = app
                            .gw
                            .facets
                            .registered_facets(&s.cache_key())
                            .await
                            .unwrap_or_default();
                        if perms_changed {
                            for (key, branch) in &registered {
                                if branch != target_branch || projected_key.as_ref() == Some(key) {
                                    continue;
                                }
                                let _ = app
                                    .gw
                                    .facets
                                    .arm_branch_revocation_fence(key, target_branch, remote_head)
                                    .await;
                            }
                        }
                        app.release_write_guard_and_notify_ci(
                            _write_guard,
                            &s.tenant,
                            identity,
                            notify,
                        )
                        .await;
                        let author_ms = publication.elapsed().as_millis();
                        let mut obsolete = Vec::new();
                        if perms_changed {
                            if let Ok(acl_after) = app.gw.policy.rules_at(s, after).await {
                                let mut active = HashMap::new();
                                let mut complete = true;
                                for person in acl_after.users.keys() {
                                    match app.gw.policy.view_native_at(s, after, person).await {
                                        Ok(Some(native)) => {
                                            let Ok(periods) =
                                                gitfacet_engine::periods_codec::from_native_view_checked(
                                                    &native,
                                                    |commit| Oid::from_hex(commit).ok(),
                                                )
                                            else {
                                                complete = false;
                                                continue;
                                            };
                                            if !periods.rules.is_empty() {
                                                let key = FacetKey {
                                                    repo: s.cache_key(),
                                                    filter_hash: periods.filter_hash,
                                                };
                                                active.insert(key, periods);
                                            }
                                        }
                                        Ok(None) => {}
                                        Err(_) => complete = false,
                                    }
                                }
                                if complete {
                                    obsolete.extend(registered.into_iter().filter(
                                        |(key, branch)| {
                                            branch == target_branch
                                                && projected_key.as_ref() != Some(key)
                                                && !active.contains_key(key)
                                        },
                                    ));
                                }
                                for (key, periods) in active {
                                    if projected_key.as_ref() != Some(&key) {
                                        fanout_targets.push(FanoutTarget {
                                            key,
                                            branch: target_branch.to_owned(),
                                            periods: Some(periods),
                                        });
                                    }
                                }
                            }
                        } else {
                            for (key, branch) in registered {
                                if branch == target_branch && projected_key.as_ref() != Some(&key) {
                                    fanout_targets.push(FanoutTarget {
                                        key,
                                        branch,
                                        periods: None,
                                    });
                                }
                            }
                        }
                        let policy_ms = publication.elapsed().as_millis() - author_ms;
                        let count = fanout_targets.len();
                        let mut updated = 0;
                        let mut failed = 0;
                        let published = if count == 0 {
                            true
                        } else {
                            app.gw
                                .facets
                                .publish_push_and_fanout(FanoutRequest {
                                    upstream_head: remote_head,
                                    targets: fanout_targets,
                                })
                                .await
                                .map(|outcome| {
                                    updated = outcome.updated;
                                    failed = outcome.failed.len();
                                    failed == 0 && updated == count
                                })
                                .unwrap_or_else(|_| {
                                    failed = 1;
                                    false
                                })
                        };
                        let fanout_ms = publication.elapsed().as_millis() - author_ms - policy_ms;
                        // All prefix borrowers have finished. A newer push may have
                        // reactivated an obsolete namespace while the lock was released.
                        if published && !obsolete.is_empty() {
                            let _guard = app.gw.policy.push_lock(s).lock_owned().await;
                            if app.gw.facets.main_head(&s.cache_key(), target_branch).await
                                == Ok(remote_head)
                            {
                                for (key, branch) in obsolete {
                                    let _ = app.gw.facets.prune_facet_branch(&key, &branch).await;
                                }
                            }
                        }
                        tracing::info!(
                            author_ms,
                            policy_ms,
                            fanout_ms,
                            targets = count,
                            updated,
                            failed,
                            published,
                            total_ms = publication.elapsed().as_millis(),
                            "push publication"
                        );
                    } else {
                        app.release_write_guard_and_notify_ci(
                            _write_guard,
                            &s.tenant,
                            identity,
                            notify,
                        )
                        .await;
                    }
                } else {
                    app.release_write_guard_and_notify_ci(
                        _write_guard,
                        &s.tenant,
                        identity,
                        notify,
                    )
                    .await;
                }
                let rights_changed = app
                    .gw
                    .policy
                    .permissions_changed(s, &head, &tip)
                    .await
                    .unwrap_or(false);
                let note = app
                    .view_check(
                        s,
                        identity,
                        branch_user,
                        &tip,
                        &view_tip,
                        target_branch,
                        rights_changed,
                        &policy,
                    )
                    .await;
                Ok(Verdict::Accepted {
                    tip,
                    note,
                    recorded_as,
                })
            }
            PushOutcome::Unknown => Ok(Verdict::Unknown),
            PushOutcome::Refused { .. } => {
                if !is_main {
                    app.rollback_inserted_provenance(
                        s,
                        identity,
                        &inserted_provenance,
                        branch_user,
                    )
                    .await;
                }
                if done.failure == UpstreamFailure::Conflict {
                    if let Ok(snapshot) = app.gw.policy.branches_locked(s).await {
                        app.remember_branches(s, snapshot);
                    }
                    return if creating {
                        Ok(create_refusal(&cmd.name))
                    } else {
                        refuse(Code::FastForward)
                    };
                }
                let refusal =
                    Refusal::with(&branch_ref, Code::Upstream, done.failure.explanation());
                Ok(Verdict::Refused(vec![refusal]))
            }
        }
    }

    /// Hourly creation quota. Branches and tags (`kind`) are counted separately.
    fn limit_ref_creation(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        name: &str,
        kind: &str,
    ) -> Option<Verdict> {
        let limit = self
            .gw
            .cfg
            .limits
            .branch_creates_per_hour
            .or_else(|| (self.gw.identity.name() != "dev").then_some(10));
        let key = format!(
            "{}\u{0}{}\u{0}{}\u{0}{kind}",
            s.cache_key().as_str(),
            identity.issuer.as_deref().unwrap_or(""),
            identity.external_subject
        );
        let now = Instant::now();
        if let Some(limit) = limit {
            let mut table = self.branch_creations.lock().unwrap();
            let mut events = table.get(&key).unwrap_or_default();
            events.retain(|at| now.saturating_duration_since(*at) < Duration::from_secs(3600));
            if events.len() >= limit {
                return Some(Verdict::Refused(vec![Refusal::with(
                    name,
                    Code::RateLimit,
                    format!("too many {kind} creations, retry later"),
                )]));
            }
            events.push(now);
            table.insert(key, events);
        }

        None
    }

    /// After an accepted push: the identity's view of the written commit C (`tip`) should be
    /// `expected`, the client's commit or its copy with a rewritten author. A mismatch no longer
    /// turns a written push into a refusal (#83): it is logged and the client gets a fixed
    /// warning. If the view cannot be computed, only a log line.
    #[allow(clippy::too_many_arguments)]
    async fn view_check(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        user: &str,
        tip: &str,
        expected: &str,
        branch: &str,
        rights_changed: bool,
        policy: &crate::proxy::MainPolicySnapshot,
    ) -> Option<&'static str> {
        let view = match self
            .ensure_facet_view_with_policy(s, identity, branch, tip, policy)
            .await
        {
            Ok(crate::proxy::BranchState::Visible(view)) => Some(view.tip),
            _ => None,
        };
        match view {
            None => {
                tracing::warn!(user_id = %log_id(user), error_kind = "view_unavailable", "view of the written commit not computable after an accepted push");
                None
            }
            Some(a) if a == expected => None,
            Some(_) => {
                if rights_changed {
                    tracing::warn!(
                        user_id = %log_id(user), error_kind = "view_differs",
                        "push view differs after a permissions change"
                    );
                } else {
                    tracing::error!(
                        user_id = %log_id(user), error_kind = "view_differs",
                        "ALERT: push written but the identity's view of the written commit is not the pushed commit"
                    );
                }
                Some(VIEW_DIFFERS)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn relate_read_back_tip_mode<P: PolicyStore + 'static>(
    work: &Work,
    policy: &AclStore<P>,
    s: &RepoSession,
    g: &str,
    head: &str,
    tip: &str,
    write_upstream: &str,
    direct_write: bool,
    fetch_refspec: &str,
    sync_cause: &'static str,
    rewrite: bool,
    use_shared_head: bool,
) -> Result<Observed> {
    let local = work.has_commit(g).await;
    let shared = !local
        && use_shared_head
        && policy
            .try_sync_head(s, g, sync_cause)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .is_some();
    if !local && !shared {
        work.fetch_ref_direct(
            write_upstream,
            fetch_refspec,
            direct_write,
            upstream_secret(s),
        )
        .await?;
    }
    if rewrite {
        work.relate_direct_rewrite(g, head, tip).await
    } else {
        work.relate_direct(g, head, tip).await
    }
}

/// Session upstream access as a secret value (never passed in git CLI arguments).
pub(crate) fn upstream_secret(s: &RepoSession) -> Option<Secret> {
    s.upstream.authorization.clone().map(Secret::new)
}

/// Response for a parsed push: per-ref status report, messages on band 2.
struct Outcome {
    sideband: bool,
    report: bool,
    refs: Vec<String>,
}

impl Outcome {
    fn unknown_message(&self) -> String {
        self.refs
            .first()
            .and_then(|reference| command_outcome_unknown(reference))
            .unwrap_or_else(|| OUTCOME_UNKNOWN.to_string())
    }

    fn respond(&self, refusals: &[Refusal]) -> Response<Body> {
        let status = refusal_status(refusals);
        self.reply(&render_refusals(refusals), status)
    }

    /// Fixed `messages` on band 2 (git prints them after `remote: `), then the same status for
    /// every ref: `ok`, or `ng` with `reason`.
    fn reply(&self, messages: &[String], status: Result<(), &str>) -> Response<Body> {
        let body = self.result(messages, status);
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-receive-pack-result",
                )
                .body(Body::from(body))
                .unwrap(),
        )
    }

    /// Body of [`Self::reply`].
    fn result(&self, messages: &[String], status: Result<(), &str>) -> Vec<u8> {
        let refs: Vec<(String, Result<(), String>)> = self
            .refs
            .iter()
            .map(|r| (r.clone(), status.map_err(str::to_string)))
            .collect();
        pktline::receive_result(self.sideband, self.report, messages, &refs)
    }
}

fn refusal_status(refusals: &[Refusal]) -> Result<(), &'static str> {
    if refusals.is_empty() {
        Ok(())
    } else if refusals.iter().any(|r| r.code == Code::FastForward) {
        Err(FETCH_FIRST_REASON)
    } else {
        Err(NG_REASON)
    }
}

/// Git's keepalive packet (`builtin/receive-pack.c`, `copy_to_sideband`): an empty packet on
/// sideband 1, the data band. It carries no byte of the status report, and git skips it
/// without printing anything.
pub(crate) const KEEPALIVE: &[u8] = b"0005\x01";
/// Message reported in the Git status when an error response cannot be relayed as is (#85).
const STREAM_ERROR_FALLBACK: &str = "git-acl: Git server unavailable";
const FETCH_FIRST_REASON: &str = "fetch first";
/// Longest error message relayed in the Git status.
const STREAM_ERROR_MAX: usize = 200;

/// Result of a push processing, before it becomes a response.
enum Finished {
    /// Status report: fixed `messages` on band 2, then the same status for every ref.
    Report {
        messages: Vec<String>,
        status: Result<(), &'static str>,
    },
    /// Error response decided after the body was read (`502`, `503`, `403`, `500`), body read
    /// back in memory (always one fixed line from this crate).
    Http {
        parts: axum::http::response::Parts,
        body: axum::body::Bytes,
    },
    /// The processing task failed (panic, cancellation): the write may have been attempted, so
    /// "push outcome unknown", counted as an error.
    Failed,
}

impl Finished {
    /// Fixed name of the outcome, for the log line of a push that outlived its response.
    fn label(&self) -> &'static str {
        match self {
            Finished::Report { status: Ok(()), .. } => "accepted",
            Finished::Report {
                status: Err(UNKNOWN_REASON),
                ..
            }
            | Finished::Failed => "unknown",
            Finished::Report { .. } => "refused",
            Finished::Http { .. } => "error",
        }
    }

    fn unknown(message: String) -> Self {
        Finished::Report {
            messages: vec![message],
            status: Err(UNKNOWN_REASON),
        }
    }

    fn refused(refusals: &[Refusal]) -> Self {
        Finished::Report {
            messages: render_refusals(refusals),
            status: refusal_status(refusals),
        }
    }

    /// A Git status can carry a refusal or an unknown write outcome while the HTTP response is
    /// still 200. Keep telemetry aligned with the status rather than classifying every report as
    /// an HTTP success.
    fn report_outcome(status: Result<(), &'static str>) -> PhaseOutcome {
        match status {
            Ok(()) => PhaseOutcome::Ok,
            Err(UNKNOWN_REASON) => PhaseOutcome::Error,
            Err(_) => PhaseOutcome::Refused,
        }
    }

    async fn http(resp: Response<Body>) -> Self {
        let (parts, body) = resp.into_parts();
        let body = axum::body::to_bytes(body, 64 << 10)
            .await
            .unwrap_or_default();
        Finished::Http { parts, body }
    }

    /// The whole response, as before keepalive packets existed.
    fn response(self, outcome: &Outcome) -> Response<Body> {
        match self {
            Finished::Report { messages, status } => {
                // A whole response keeps the outcome derived from its HTTP status. A Git
                // refusal is still an HTTP 200 response, so only the unknown-write marker
                // needs to override the request outcome before the body is finished. Refusals
                // are mapped to `refused` on `push.run`; the request itself remains `ok` as it
                // did before keepalive support.
                if matches!(status, Err(UNKNOWN_REASON)) {
                    telemetry::carry().set_outcome(PhaseOutcome::Error);
                }
                outcome.reply(&messages, status)
            }
            Finished::Http { parts, body } => Response::from_parts(parts, Body::from(body)),
            Finished::Failed => {
                telemetry::carry().set_outcome(PhaseOutcome::Error);
                outcome.reply(&[outcome.unknown_message()], Err(UNKNOWN_REASON))
            }
        }
    }

    /// The rest of a response already started with status `200` and keepalive packets (only
    /// with `side-band-64k`), with the outcome of the request and of `push.receive`.
    ///
    /// A status report is sent unchanged. An error response cannot keep its HTTP status: its
    /// fixed message becomes the `ng` reason of every ref (`! [remote rejected] main -> main
    /// (<message>)`, `git push` exits with 1, as after an HTTP error), or, if the client did
    /// not ask for a status report, a fatal error on band 3: `git push` exits with 1 too, but
    /// without `report-status` it still prints the branch as updated and moves its
    /// remote-tracking ref. A real Git client always asks for `report-status` when offered, so
    /// it never takes that path.
    fn streamed(self, outcome: &Outcome) -> (Vec<u8>, PhaseOutcome) {
        match self {
            Finished::Report { messages, status } => (
                outcome.result(&messages, status),
                Self::report_outcome(status),
            ),
            Finished::Failed => (
                outcome.result(&[outcome.unknown_message()], Err(UNKNOWN_REASON)),
                PhaseOutcome::Error,
            ),
            Finished::Http { parts, body } => {
                let msg = relayable(&body);
                tracing::info!(
                    status = parts.status.as_u16(),
                    "push error reported in the Git status (response already started)"
                );
                let bytes = if outcome.report {
                    outcome.result(&[], Err(msg))
                } else {
                    let mut out = Vec::new();
                    pktline::push_data(&mut out, format!("\u{3}{msg}\n").as_bytes());
                    out
                };
                (bytes, PhaseOutcome::of_status(parts.status))
            }
        }
    }
}

/// The fixed message of an error response, if it is one line of printable ASCII starting with
/// `git-acl: ` (every error response of this crate); otherwise [`STREAM_ERROR_FALLBACK`].
/// Nothing else ever reaches the Git status.
fn relayable(body: &[u8]) -> &str {
    let text = std::str::from_utf8(body).unwrap_or("");
    let line = text.strip_suffix('\n').unwrap_or(text);
    let ok = line.starts_with("git-acl: ")
        && line.len() <= STREAM_ERROR_MAX
        && line.bytes().all(|b| (0x20..0x7f).contains(&b));
    if ok {
        line
    } else {
        STREAM_ERROR_FALLBACK
    }
}

tokio::task_local! {
    /// State of the current push processing task ([`PushTask`]), read by [`write_starting`].
    static PUSH_TASK: Arc<std::sync::atomic::AtomicU8>;
}

/// [`PushTask`] states, one atomic value changed by compare-and-swap only: `PENDING` (checking
/// the push) → `WRITING` (upstream write started, [`write_starting`]) or `CANCELLED` (response
/// dropped before, task aborted); `WRITING` → `DETACHED` (response dropped during the write);
/// any but `CANCELLED` → `DONE` (task ended). The write starts only from `WRITING`, the abort only from
/// `CANCELLED`: never both.
const PENDING: u8 = 0;
const WRITING: u8 = 1;
const CANCELLED: u8 = 2;
const DETACHED: u8 = 3;
const DONE: u8 = 4;

/// Called just before the upstream write. `false`: the response was dropped and the task is
/// being aborted, so the write must not start. Outside a [`PushTask`] (no keepalive), `true`.
fn write_starting() -> bool {
    PUSH_TASK
        .try_with(|st| {
            match st.compare_exchange(PENDING, WRITING, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => true,
                Err(now) => now != CANCELLED,
            }
        })
        .unwrap_or(true)
}

/// Push processing in its own task (#85). A task that panicked or was cancelled gives
/// [`Finished::Failed`]: the write may have been attempted.
///
/// Dropping this handle (client gone, end of the shutdown drain) aborts the task before the
/// upstream write starts, as a dropped handler was cancelled before. Once the write has started,
/// the task is left to finish (write, then read-back, within their existing time limits, push
/// permit held until then) and logs its outcome with fixed text: aborting it then would kill
/// the local `git push`, which may still complete the write upstream, and leave
/// no trace of what happened. The shutdown drain waits for it within `GITACL_DRAIN_SECS`. The
/// choice between the two is one compare-and-swap on the task's state (see [`PENDING`]).
struct PushTask {
    handle: tokio::task::JoinHandle<Finished>,
    state: Arc<std::sync::atomic::AtomicU8>,
}

impl PushTask {
    /// Convenience constructor used by tests that do not have a tenant label available.
    #[cfg(test)]
    fn spawn<F>(fut: F) -> Self
    where
        F: Future<Output = Finished> + Send + 'static,
    {
        Self::spawn_in("test", fut)
    }

    fn spawn_in<F>(_tenant: &str, fut: F) -> Self
    where
        F: Future<Output = Finished> + Send + 'static,
    {
        let state = Arc::new(std::sync::atomic::AtomicU8::new(PENDING));
        let st = Arc::clone(&state);
        let handle = tokio::spawn(PUSH_TASK.scope(Arc::clone(&state), async move {
            // A panic is caught here, inside the task, so that its fixed line is written even
            // when nobody awaits the result any more (response dropped during the write). Its
            // future, and the push permit it holds, are dropped with `CatchPanic`. The panic's
            // message never reaches the logs (only the process's panic hook prints it).
            let done = match CatchPanic(Box::pin(fut)).await {
                Ok(d) => d,
                Err(_) => {
                    tracing::error!(
                        error_kind = "push_task_failed",
                        "push processing task failed: outcome unknown"
                    );
                    Finished::Failed
                }
            };
            // `CANCELLED` stays: the task ended on its own before the abort reached it.
            let mut v = st.load(Ordering::SeqCst);
            let detached = loop {
                if v == CANCELLED {
                    break false;
                }
                match st.compare_exchange(v, DONE, Ordering::SeqCst, Ordering::SeqCst) {
                    Ok(_) => break v == DETACHED,
                    Err(now) => v = now,
                }
            };
            if detached {
                tracing::info!(
                    outcome = done.label(),
                    "push finished after its response was dropped"
                );
            }
            done
        }));
        PushTask { handle, state }
    }
}

struct CatchPanic<F: ?Sized>(Pin<Box<F>>);

impl<F: Future + ?Sized> Future for CatchPanic<F> {
    type Output = std::thread::Result<F::Output>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let inner = self.0.as_mut();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.poll(cx))) {
            Ok(p) => p.map(Ok),
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}

impl Future for PushTask {
    type Output = Finished;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Finished> {
        // A panic was already caught and logged inside the task: an error here is a
        // cancellation (runtime shutting down).
        Pin::new(&mut self.handle).poll(cx).map(|r| {
            r.unwrap_or_else(|_| {
                tracing::error!("push processing task failed: outcome unknown");
                Finished::Failed
            })
        })
    }
}

impl Drop for PushTask {
    fn drop(&mut self) {
        let cas = |from, to| {
            self.state
                .compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        };
        if cas(PENDING, CANCELLED) {
            self.handle.abort();
        } else if cas(WRITING, DETACHED) {
            tracing::info!(
                "push response dropped after the upstream write started: processing continues to its outcome"
            );
        }
    }
}

/// Response of a push whose processing outlasts the keepalive interval (#85): status `200`,
/// then [`KEEPALIVE`] at once and every `every` until the processing ends, then the result
/// ([`Finished::streamed`]). The body owns the processing task: if the connection drops (client
/// gone, end of the shutdown drain), the body is dropped with the task handle ([`PushTask`]:
/// aborted before the upstream write, run to its logged outcome after), and `git push` fails on
/// the missing status.
struct Streamed {
    task: Option<PushTask>,
    tick: Pin<Box<tokio::time::Sleep>>,
    every: Duration,
    first: bool,
    outcome: Outcome,
    trace: telemetry::Carried,
    received: Instant,
}

impl Streamed {
    fn response(
        task: PushTask,
        every: Duration,
        outcome: Outcome,
        received: Instant,
    ) -> Response<Body> {
        let body = Streamed {
            task: Some(task),
            tick: Box::pin(tokio::time::sleep(every)),
            every,
            first: true,
            outcome,
            trace: telemetry::carry(),
            received,
        };
        let mut r = no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-receive-pack-result",
                )
                .body(Body::from_stream(body))
                .unwrap(),
        );
        r.extensions_mut().insert(telemetry::Deferred);
        r
    }
}

impl futures_core::Stream for Streamed {
    type Item = Result<axum::body::Bytes, std::convert::Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        let Some(task) = this.task.as_mut() else {
            return Poll::Ready(None);
        };
        if let Poll::Ready(done) = Pin::new(task).poll(cx) {
            this.task = None;
            let (bytes, outcome) = done.streamed(&this.outcome);
            this.trace.set_outcome(outcome);
            this.trace
                .record(Phase::PushReceive, outcome, this.received);
            return Poll::Ready(Some(Ok(bytes.into())));
        }
        let due = this.first || this.tick.as_mut().poll(cx).is_ready();
        if due {
            this.first = false;
            let next = tokio::time::Instant::now() + this.every;
            this.tick.as_mut().reset(next);
            return Poll::Ready(Some(Ok(axum::body::Bytes::from_static(KEEPALIVE))));
        }
        Poll::Pending
    }
}

impl Drop for Streamed {
    fn drop(&mut self) {
        if self.task.is_some() {
            // The task is aborted with it, unless the upstream write has started (`PushTask`).
            tracing::info!("push response dropped before the result");
            self.trace
                .record(Phase::PushReceive, PhaseOutcome::Aborted, self.received);
        }
    }
}

/// Maximum idle delay between chunks of a push body.
const BODY_IDLE: Duration = Duration::from_secs(30);
/// Minimum average throughput of a push body after [`BODY_IDLE`] (slowloris protection, SEC-05).
const MIN_BODY_RATE: u64 = 1024;
/// Maximum body read for an identity with no write rights: enough to return per-path refusals
/// for a small push, never a decompression bomb (SEC-04).
const NO_WRITE_BODY_CAP: u64 = 4 << 20;
/// Single refusal message for an invalid or incomplete pack (SEC-03): same message regardless
/// of which object is missing, without any object ID.
const BAD_PACK: &str = "incomplete pack or invalid Git object";
const TOO_MANY: &str = "too many pushes, retry in one minute";
pub(crate) const TOO_MANY_QUEUED: &str = "git-acl: too many pushes queued: retry in 30 s";

/// Refusal to retry later: `status` with `Retry-After: <secs>`.
pub(crate) fn retry_later(status: StatusCode, msg: &str, secs: u64) -> Response<Body> {
    let mut r = text(status, msg);
    r.headers_mut().insert(header::RETRY_AFTER, secs.into());
    r
}

/// Log-safe summary of an upstream write refusal: only the "response status" lines added by
/// upstream, without the upstream response body (free-form, potentially sensitive text).
fn upstream_summary(err: &str) -> String {
    let statuses: Vec<&str> = err
        .lines()
        .filter_map(|l| {
            let i = l.find("response status:")?;
            Some(l[i + "response status:".len()..].trim())
        })
        .collect();
    if statuses.is_empty() {
        "git push failed (upstream detail not logged)".to_string()
    } else {
        format!("upstream status {}", statuses.join(", "))
    }
}

/// Received packfile, stored in a file inside the temporary repo.
struct PackFile {
    path: PathBuf,
    offset: u64,
    len: u64,
}

impl PackFile {
    fn open(&self) -> Result<std::fs::File> {
        use std::io::{Seek, SeekFrom};
        let mut f = std::fs::File::open(&self.path)?;
        f.seek(SeekFrom::Start(self.offset))?;
        Ok(f)
    }
}

/// Answer to Git's pre-flight request (`0000` body): access checked, nothing else done.
fn preflight_ok() -> Response<Body> {
    no_store(
        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-result",
            )
            .body(Body::empty())
            .unwrap(),
    )
}

/// Git's pre-flight request, admitted without a permit (declared `Content-Length: 4`): the
/// body is read in memory, at most 4 bytes within [`BODY_IDLE`], and must be exactly `0000`.
/// Anything else (longer, other bytes, compressed, too slow) is refused 400.
async fn preflight(user: &str, body: Body, gzip: bool) -> Response<Body> {
    use http_body_util::BodyExt;
    let unreadable = || text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
    if gzip {
        tracing::info!(user_id = %log_id(user), "push refused: compressed pre-flight request");
        return unreadable();
    }
    let read = async {
        let mut body = body;
        let mut buf = Vec::with_capacity(PREFLIGHT_LEN as usize);
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| BodyError::Io(e.to_string()))?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            telemetry::add_bytes_in(data.len() as u64);
            if buf.len() + data.len() > PREFLIGHT_LEN as usize {
                return Err(BodyError::TooBig);
            }
            buf.extend_from_slice(&data);
        }
        Ok(buf)
    };
    let read = telemetry::timed(
        Phase::RequestBody,
        async {
            tokio::time::timeout(BODY_IDLE, read)
                .await
                .unwrap_or_else(|_| Err(BodyError::Io("idle body".into())))
        },
        |r| match r {
            Ok(_) => PhaseOutcome::Ok,
            Err(_) => PhaseOutcome::Refused,
        },
    )
    .await;
    match read {
        Ok(b) if b == b"0000" => preflight_ok(),
        Ok(_) => {
            tracing::info!(user_id = %log_id(user), "push refused: not a pre-flight request");
            unreadable()
        }
        Err(BodyError::TooBig) => {
            tracing::info!(user_id = %log_id(user), "push refused: body longer than its pre-flight declaration");
            unreadable()
        }
        Err(BodyError::Io(_e)) => {
            tracing::info!(user_id = %log_id(user), error_kind = "preflight_interrupted", "pre-flight request interrupted");
            unreadable()
        }
    }
}

enum BodyError {
    TooBig,
    Io(String),
}

/// Streams body into `path` (0600), up to `cap` bytes; aborts after [`BODY_IDLE`] with no
/// data or if average rate drops below [`MIN_BODY_RATE`].
async fn read_body_to_file(body: Body, path: &Path, cap: u64) -> Result<(), BodyError> {
    use http_body_util::BodyExt;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| BodyError::Io(e.to_string()))?;
    let mut file = tokio::fs::File::from_std(file);
    let mut body = body;
    let started = std::time::Instant::now();
    let mut written: u64 = 0;
    loop {
        let frame = match tokio::time::timeout(BODY_IDLE, body.frame()).await {
            Err(_) => return Err(BodyError::Io("idle body".into())),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(BodyError::Io(e.to_string())),
            Ok(Some(Ok(f))) => f,
        };
        let Ok(data) = frame.into_data() else {
            continue;
        };
        written += data.len() as u64;
        telemetry::add_bytes_in(data.len() as u64);
        if written > cap {
            // The part under the cap is kept: the ref command is at its start.
            let kept = data.len() - (written - cap) as usize;
            let _ = file.write_all(&data[..kept]).await;
            let _ = file.flush().await;
            return Err(BodyError::TooBig);
        }
        file.write_all(&data)
            .await
            .map_err(|e| BodyError::Io(e.to_string()))?;
        let elapsed = started.elapsed();
        if elapsed > BODY_IDLE && written < MIN_BODY_RATE * elapsed.as_secs() {
            return Err(BodyError::Io("body too slow".into()));
        }
    }
    file.flush()
        .await
        .map_err(|e| BodyError::Io(e.to_string()))?;
    Ok(())
}

/// Streaming gzip decompression from `src` to `dst`, up to `cap` uncompressed bytes.
fn gunzip_file(src: &Path, dst: &Path, cap: u64) -> Result<(), BodyError> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let io = |e: std::io::Error| BodyError::Io(e.to_string());
    let input = std::fs::File::open(src).map_err(io)?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .map_err(io)?;
    let mut dec = flate2::read::GzDecoder::new(std::io::BufReader::new(input)).take(cap + 1);
    let n = std::io::copy(&mut dec, &mut out).map_err(io)?;
    if n > cap {
        return Err(BodyError::TooBig);
    }
    Ok(())
}

/// Head of the file (push commands), up to `max` bytes.
fn read_head(path: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(max as u64)
        .read_to_end(&mut buf)?;
    Ok(buf)
}

/// Ref named by the first command of a body received in part; `None` when it cannot be read.
fn received_target(path: &Path, gzip: bool) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let source: Box<dyn Read> = if gzip {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut head = Vec::new();
    // A truncated gzip stream ends with an error: what was decompressed before it is enough.
    let _ = source.take(COMMANDS_SLACK as u64).read_to_end(&mut head);
    let request = pktline::parse_receive_request(&head).ok()?;
    request.commands.first().map(|command| command.name.clone())
}

fn too_big(branch_ref: &str) -> Response<Body> {
    // Body not read in full: no status report possible, client displays the error line.
    text(
        StatusCode::PAYLOAD_TOO_LARGE,
        &Refusal::new(branch_ref, Code::PushTooLarge).line(),
    )
}

/// Returns the short branch name only for a single, valid `refs/heads/<B>` ref.
/// This mirrors `git check-ref-format --branch` for the refname grammar used by the gateway.
fn command_branch(name: &str) -> Option<&str> {
    let branch = name.strip_prefix("refs/heads/")?;
    gitacl_core::fsutil::valid_push_branch_name(branch).then_some(branch)
}

fn create_refusal(name: &str) -> Verdict {
    Verdict::Refused(vec![Refusal::with(
        name,
        Code::Branch,
        "cannot create branch from the supplied source",
    )])
}

/// Check a complete single-parent chain and any shallow boundaries supplied by the client:
/// - `commits` is non-empty;
/// - `commits[0]` has exact single parent `base`, each `commits[i]` has exact single parent
///   `commits[i - 1]`, and `commits.last()` equals `new_tip`;
/// - no pushed commit OID in `(base, new_tip]` appears in `shallow_oids` (unrelated historical
///   shallow OIDs such as `base` or stale pre-rewrite entries are allowed).
fn validate_linear_chain(
    base: &str,
    new_tip: &str,
    commits: &[(String, Option<String>)],
    shallow_oids: &[String],
) -> bool {
    if commits.is_empty() {
        return false;
    }
    let shallow_set: std::collections::HashSet<&str> =
        shallow_oids.iter().map(String::as_str).collect();
    let mut expected_parent = base;
    for (id, parent) in commits {
        if parent.as_deref() != Some(expected_parent) {
            return false;
        }
        if shallow_set.contains(id.as_str()) {
            return false;
        }
        expected_parent = id.as_str();
    }
    expected_parent == new_tip
}

/// Audit operation of a ref command, and whether it targets the default branch (`None`: a tag).
fn audited(ref_name: &str, default_branch: &str) -> (&'static str, Option<bool>) {
    if ref_name.starts_with("refs/tags/") {
        return ("tag_push", None);
    }
    let is_default = command_branch(ref_name) == Some(default_branch);
    ("push", Some(is_default))
}

/// What a push knew when it gave its verdict, for the audit event.
#[derive(Default)]
struct Seen {
    /// Directory name used for the permission checks.
    person: OnceLock<String>,
    /// Upstream value of the pushed branch or tag before the push (zero id for a creation).
    head: OnceLock<String>,
}

enum Verdict {
    /// Written: the upstream tip is the replayed commit (`tip`, zero id for a deletion). `note`:
    /// fixed warning for the client. `recorded_as`: the caller's canonical Git identity, when it
    /// replaced the author or committer of a pushed commit, or the tagger of a tag (Q-67).
    Accepted {
        tip: String,
        note: Option<&'static str>,
        recorded_as: Option<String>,
    },
    Refused(Vec<Refusal>),
    /// A write was attempted and the upstream tip could not confirm or rule it out (#83).
    Unknown,
    Http(Response<Body>),
}

/// What the upstream tip G, read back after a write attempt, says about the written commit C
/// (child of the base H).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Observed {
    /// G is C.
    Tip,
    /// G descends from C: another push landed on top of it.
    Descendant,
    /// G is H.
    Base,
    /// G descends from H and its complete history above H lacks C: C can no longer land.
    Moved,
    /// G unreadable, or not related to C and H within the bounds (for example a stale read
    /// older than H, or history beyond the fetch depth).
    Unknown,
}

/// Outcome of a push once a write was attempted; the upstream tip decides (#83).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PushOutcome {
    Accepted,
    /// Failed status with [`OUTCOME_UNKNOWN`]: never a refusal for a commit that may be written.
    Unknown,
    /// The commit is not upstream. `head_moved`: the tip is no longer the base H.
    Refused {
        head_moved: bool,
    },
}

/// What the write call to upstream returned (#83).
struct WriteCall {
    /// Exit status of `git push`.
    ok: bool,
    /// The upstream's explicit refusal of the branch ([`upstream_refusal`]): its reason.
    refusal: Option<String>,
    /// Full error output: debug logs and token eviction only, never a proof or a client line.
    stderr: String,
    /// Git rejected the exact `--force-with-lease` before the upstream write.
    lease_conflict: bool,
}

impl WriteCall {
    fn new(direct: bool, ok: bool, stdout: &str, stderr: &str, branch: &str) -> Self {
        let lease_conflict = !ok && lease_refusal(stdout, branch);
        WriteCall {
            ok,
            refusal: if ok {
                None
            } else if direct {
                direct_refusal(stdout, branch)
                    .or_else(|| lease_conflict.then(|| "stale info".to_string()))
            } else {
                upstream_refusal(stdout, stderr, branch)
                    .or_else(|| lease_conflict.then(|| "stale info".to_string()))
            },
            stderr: stderr.to_string(),
            lease_conflict,
        }
    }

    /// The call itself failed (timeout, spawn error): no output, no answer.
    fn failed() -> Self {
        WriteCall {
            ok: false,
            refusal: None,
            stderr: String::new(),
            lease_conflict: false,
        }
    }
}

/// A direct upstream push has no upstream sideband. Accept only Git's porcelain status for the
/// requested branch, never free-form stderr, as proof of an explicit upstream refusal.
pub(crate) fn direct_refusal(stdout: &str, branch: &str) -> Option<String> {
    porcelain_refusal(stdout, &[&format!("refs/heads/{branch}"), branch])
}

fn porcelain_refusal(stdout: &str, destinations: &[&str]) -> Option<String> {
    stdout.lines().find_map(|line| {
        let mut fields = line.split('\t');
        if fields.next() != Some("!") {
            return None;
        }
        let refs = fields.next()?;
        let destination = refs.rsplit_once(':').map_or(refs, |(_, dst)| dst);
        if !destinations.contains(&destination) {
            return None;
        }
        let status = fields.next()?.trim();
        status
            .strip_prefix("[remote rejected] (")
            .or_else(|| status.strip_prefix("[rejected] ("))
            .and_then(|reason| reason.strip_suffix(')'))
            .map(str::to_string)
    })
}

/// The upstream's explicit refusal of `branch`, as relayed by upstream (#83), or `None`. Two
/// status lines are required, a keyword elsewhere in the output never counts:
/// - ours: the `--porcelain` status of `refs/heads/<branch>` on stdout is a rejection (`!`);
/// - the upstream's: upstream pushes to the upstream with its own `git push` and relays that
///   command's output on the sideband, so the upstream's status for the branch arrives as
///   `remote:  ! [rejected] <src> -> <branch> (<reason>)` or `[remote rejected]`, with a
///   single `remote:` prefix (lines the upstream itself sends arrive as `remote: remote:`).
///
/// Returns that line's reason. upstream answers `(hook declined)` on our status line for every
/// failure, including its own failures after the upstream applied the write (answer lost,
/// upstream stopped): without the upstream's status line, no proof.
fn upstream_refusal(stdout: &str, stderr: &str, branch: &str) -> Option<String> {
    let full = format!("refs/heads/{branch}");
    let ours = stdout.lines().any(|l| {
        let mut f = l.split('\t');
        f.next() == Some("!")
            && f.next()
                .and_then(|refs| refs.rsplit_once(':'))
                .is_some_and(|(_, dst)| dst == full)
    });
    if !ours {
        return None;
    }
    stderr.lines().find_map(|l| {
        // upstream prefixes the upstream line once. A line without this prefix is not proof that
        // the upstream itself answered and must remain unknown.
        let rest = l.strip_prefix("remote:")?.trim();
        if rest.starts_with("remote:") {
            return None;
        }
        parse_rejection_line(rest, branch)
    })
}

fn parse_rejection_line(rest: &str, branch: &str) -> Option<String> {
    let rest = rest
        .strip_prefix("! [rejected]")
        .or_else(|| rest.strip_prefix("! [remote rejected]"))?;
    let (_, after) = rest.split_once(" -> ")?;
    let (dst, reason) = after.split_once(" (")?;
    if dst.trim() != branch && dst.trim() != format!("refs/heads/{branch}") {
        return None;
    }
    reason.strip_suffix(')').map(str::to_string)
}

/// Whether Git rejected the exact expected-old-oid lease before the remote write. upstream emits the
/// normal porcelain status line for this case, without an upstream status line to relay.
fn lease_refusal(stdout: &str, branch: &str) -> bool {
    let full = format!("refs/heads/{branch}");
    stdout.lines().any(|line| {
        let mut fields = line.split('\t');
        fields.next() == Some("!")
            && fields.next().is_some_and(|refs| {
                refs == full || refs.rsplit_once(':').is_some_and(|(_, dst)| dst == full)
            })
            && fields
                .next()
                .is_some_and(|status| status.trim() == "[rejected] (stale info)")
    })
}

pub(crate) fn force_with_lease(branch: &str, head: &str) -> String {
    format!("--force-with-lease=refs/heads/{branch}:{head}")
}

/// Final decision after a write attempt (#83).
struct Concluded {
    outcome: PushOutcome,
    /// Cause shown to the client when refused: `Conflict` when the tip moved, otherwise
    /// classified from the upstream's status line only.
    failure: UpstreamFailure,
    seen: Observed,
    /// Last tip read, for logs.
    after: Option<String>,
}

/// Reads the upstream tip back ([`read_back_loop`]) and decides ([`decide_outcome`]). Logs
/// an alert, with fixed text, when the outcome stays unknown.
async fn conclude<R, RF, A, AF>(
    write: &WriteCall,
    read: R,
    relate: A,
    base: &str,
    tip: &str,
    tenant: &str,
    budget: Duration,
) -> Concluded
where
    R: FnMut() -> RF,
    RF: std::future::Future<Output = Result<String>>,
    A: FnMut(String) -> AF,
    AF: std::future::Future<Output = Result<Observed>>,
{
    let answered = !write.ok && write.refusal.is_some();
    let (seen, after) =
        read_back_loop(read, relate, base, tip, write.ok, answered, tenant, budget).await;
    // A stale-info status is emitted by git before uploading a packfile, so a non-positive
    // read-back (including a rollback older than `base`) is conclusively a conflict. Still honor
    // a positive read-back (`Tip` or `Descendant`): e.g. two concurrent pushes of the identical
    // commit where the second sees `(stale info)` after the first landed `tip`.
    let outcome = if write.lease_conflict && !matches!(seen, Observed::Tip | Observed::Descendant) {
        PushOutcome::Refused { head_moved: true }
    } else {
        decide_outcome(write.ok, answered, seen)
    };
    let failure = match outcome {
        PushOutcome::Refused { head_moved: true } => UpstreamFailure::Conflict,
        _ => write
            .refusal
            .as_deref()
            .map_or(UpstreamFailure::Unknown, |r| {
                classify_upstream_failure(r, false)
            }),
    };
    if outcome == PushOutcome::Unknown {
        tracing::error!(
            write_ok = write.ok, answered, ?seen,
            error_kind = "push_outcome_unknown",
            "ALERT: push outcome unknown: upstream tip unreadable, ancestry not checkable, or written commit missing"
        );
    }
    Concluded {
        outcome,
        failure,
        seen,
        after,
    }
}

/// Service token refused by the upstream (HTTP 401/403 before any ref status, so never a proof
/// that nothing was written, the outcome follows [`conclude`]): logs a fixed alert and evicts
/// the token with `evict`, so the next call requests a fresh one. This side effect is harmless
/// if the guess is wrong; no upstream text is logged. Returns whether the token was evicted.
async fn evict_refused_token<E, EF>(
    write: &WriteCall,
    outcome: PushOutcome,
    _tenant: &str,
    _repo: &str,
    evict: E,
) -> bool
where
    E: FnOnce() -> EF,
    EF: std::future::Future<Output = ()>,
{
    if outcome == PushOutcome::Accepted
        || classify_upstream_failure(&write.stderr, false) != UpstreamFailure::Denied
    {
        return false;
    }
    tracing::error!(
        error_kind = "upstream_token_denied",
        "ALERT upstream configuration: service token cannot write to upstream repository"
    );
    evict().await;
    true
}

/// Whether an observation settles the outcome, or another read may still change it. G
/// containing C settles; G past H without C settles (a fast-forward on H can no longer land,
/// and after a write reported ok rereading will not help). G on H ([`Observed::Base`], only
/// reported after [`REFUSAL_READS`] reads in a row) settles only for a failed write the
/// upstream explicitly answered (`answered`): after a write reported ok it may be a stale
/// read, after a failed write without an answer the write may still land.
fn settles(seen: Observed, write_ok: bool, answered: bool) -> bool {
    match seen {
        Observed::Tip | Observed::Descendant | Observed::Moved => true,
        Observed::Base => !write_ok && answered,
        Observed::Unknown => false,
    }
}

/// Decision after a write attempt. Only G containing C proves the write. A refusal requires a
/// failed write and either G past H without C, or G on H with an explicit upstream answer: a
/// client told "refused" never finds its commit upstream. Everything else is unknown (a write
/// reported ok whose commit is missing is an anomaly, logged as an alert).
fn decide_outcome(write_ok: bool, answered: bool, seen: Observed) -> PushOutcome {
    match seen {
        Observed::Tip | Observed::Descendant => PushOutcome::Accepted,
        Observed::Moved if !write_ok => PushOutcome::Refused { head_moved: true },
        Observed::Base if !write_ok && answered => PushOutcome::Refused { head_moved: false },
        Observed::Moved | Observed::Base | Observed::Unknown => PushOutcome::Unknown,
    }
}

/// Read-back loop (#83): reads the upstream tip G with `read`, relates a G other than C and
/// H with `relate`, and retries with backoff until the observation [`settles`] or `budget` is
/// spent. Every read and every relation is bounded by the time left to the deadline, so the
/// whole loop never exceeds `budget`. G equal to H counts as [`Observed::Base`] only from the
/// [`REFUSAL_READS`]-th read of H in a row, reads spaced by at least [`REFUSAL_READ_GAP`]
/// while a refusal is pending; before that it is unknown. A failed or late read, or relation,
/// resets the observation to unknown: an older observation is kept only for logs (the
/// returned tip). Logs carry fixed text and the workspace (`tenant`); details at debug level.
#[allow(clippy::too_many_arguments)]
async fn read_back_loop<R, RF, A, AF>(
    mut read: R,
    mut relate: A,
    base: &str,
    tip: &str,
    write_ok: bool,
    answered: bool,
    _tenant: &str,
    budget: Duration,
) -> (Observed, Option<String>)
where
    R: FnMut() -> RF,
    RF: std::future::Future<Output = Result<String>>,
    A: FnMut(String) -> AF,
    AF: std::future::Future<Output = Result<Observed>>,
{
    let deadline = tokio::time::Instant::now() + budget;
    let mut delay = READ_BACK_FIRST_DELAY;
    let mut last_tip = None;
    let mut base_reads = 0u32;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let seen = match tokio::time::timeout(left, read()).await {
            Ok(Ok(g)) => {
                let observed = if g == tip {
                    Observed::Tip
                } else if g == base {
                    Observed::Base
                } else {
                    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                    match tokio::time::timeout(left, relate(g.clone())).await {
                        Ok(Ok(o)) => o,
                        Ok(Err(_e)) => {
                            // Free-form git and upstream text: debug level only (SEC-25).
                            tracing::warn!(
                                error_kind = "ancestry_check_failed",
                                "ancestry check failed"
                            );
                            tracing::debug!(
                                error_kind = "ancestry_check_failed",
                                "ancestry check output suppressed"
                            );
                            Observed::Unknown
                        }
                        Err(_) => {
                            tracing::warn!(
                                error_kind = "ancestry_check_timeout",
                                "ancestry check timed out"
                            );
                            Observed::Unknown
                        }
                    }
                };
                last_tip = Some(g);
                observed
            }
            Ok(Err(_e)) => {
                tracing::warn!(error_kind = "tip_unreadable", "tip unreadable after write");
                tracing::debug!(
                    error_kind = "tip_unreadable",
                    "tip read-back output suppressed"
                );
                Observed::Unknown
            }
            Err(_) => {
                tracing::warn!(
                    error_kind = "tip_readback_timeout",
                    "tip read-back timed out"
                );
                Observed::Unknown
            }
        };
        base_reads = if seen == Observed::Base {
            base_reads + 1
        } else {
            0
        };
        let seen = if seen == Observed::Base && base_reads < REFUSAL_READS {
            Observed::Unknown
        } else {
            seen
        };
        if settles(seen, write_ok, answered) {
            return (seen, last_tip);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            if seen == Observed::Unknown {
                tracing::warn!(error_kind = "tip_unreadable", "upstream tip unreadable or not related to the replayed commit within the budget");
            }
            return (seen, last_tip);
        }
        let pause = if base_reads > 0 && !write_ok && answered {
            delay.max(REFUSAL_READ_GAP)
        } else {
            delay
        };
        tokio::time::sleep(pause.min(left)).await;
        delay = (delay * 2).min(READ_BACK_MAX_DELAY);
    }
}

/// URL for the git command line: filter characters that curl rejects in URLs (quotes, angle
/// brackets, spaces…) are percent-encoded as `%XX`, just like the gateway's HTTP client does
/// for other requests; upstream decodes them.
pub(crate) fn git_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            ' ' | '"' | '#' | '<' | '>' | '`' | '{' | '}' | '|' | '\\' | '^' => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            c if c.is_ascii_control() || !c.is_ascii() => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

static WORK_SEQ: AtomicU64 = AtomicU64::new(0);

/// Temporary bare repository for a push, removed on drop.
pub(crate) struct Work {
    dir: PathBuf,
    upstream_auth: Option<Secret>,
    reader_guard: Option<Arc<dyn Send + Sync>>,
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Work {
    pub(crate) async fn new(state_dir: &Path, upstream_auth: Option<Secret>) -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let root = state_dir.join("pushes");
        private_dir(&root)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let name = format!(
            "{}-{}-{nanos}",
            std::process::id(),
            WORK_SEQ.fetch_add(1, Ordering::SeqCst)
        );
        let dir = root.join(name);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .with_context(|| format!("creating {}", dir.display()))?;
        let work = Work {
            dir,
            upstream_auth,
            reader_guard: None,
        };
        work.run(&["init", "--bare", "--quiet"]).await?;
        Ok(work)
    }

    fn set_reader_guard(&mut self, guard: Arc<dyn Send + Sync>) {
        self.reader_guard = Some(guard);
    }

    /// Isolated `git` (gitcmd): cleared environment, no global/system config, service
    /// credentials via environment, never in arguments.
    fn git(&self) -> Command {
        gitcmd::git_command(&self.dir, self.upstream_auth.as_ref())
    }

    pub(crate) async fn run(&self, args: &[&str]) -> Result<String> {
        let out = gitcmd::run(self.git().args(args), Input::None).await?;
        String::from_utf8(out).context("non-UTF-8 git output")
    }

    /// Commits `tree` with the identity of `person` as author and committer
    /// ([`author::canonical_identity`]), dated now, and returns the commit id. Written as an
    /// object: `git commit-tree` strips some characters from names.
    pub(crate) async fn commit_as(
        &self,
        tree: &str,
        parent: Option<&str>,
        message: &str,
        person: &str,
        email: Option<&str>,
    ) -> Result<String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let who = format!("{} {now} +0000", author::canonical_identity(person, email));
        let parent = parent.map_or(String::new(), |id| format!("parent {id}\n"));
        let end = if message.ends_with('\n') { "" } else { "\n" };
        let object =
            format!("tree {tree}\n{parent}author {who}\ncommitter {who}\n\n{message}{end}");
        let args = ["hash-object", "-t", "commit", "-w", "--stdin"];
        let id = self.run_bytes(&args, object.as_bytes()).await?;
        Ok(String::from_utf8(id)?.trim().to_owned())
    }

    async fn output(&self, args: &[&str]) -> Result<std::process::Output> {
        gitcmd::output(self.git().args(args), Input::None).await
    }

    fn command_with_auth(&self, args: &[&str], auth: Option<&Secret>) -> Command {
        let mut command = gitcmd::git_command(&self.dir, auth);
        command.args(args);
        command
    }

    /// Like [`Self::run`], returning exit status and full stderr.
    pub(crate) async fn output_with_auth(
        &self,
        args: &[&str],
        auth: Option<Secret>,
    ) -> Result<std::process::Output> {
        let mut command = self.command_with_auth(args, auth.as_ref());
        gitcmd::output(&mut command, Input::None).await
    }

    /// Whether `commit` is already readable locally (in this repository or its alternates).
    async fn has_commit(&self, commit: &str) -> bool {
        if !is_commit_id(commit) {
            return false;
        }
        let target = format!("{commit}^{{commit}}");
        matches!(
            gitcmd::output(self.git().args(["cat-file", "-e", &target]), Input::None).await,
            Ok(out) if out.status.success()
        )
    }

    /// Fetches `refspec` directly into this isolated replay repository when the shared reference
    /// fetch lock is held by a concurrent reader.
    async fn fetch_ref_direct(
        &self,
        remote_url: &str,
        refspec: &str,
        direct_write: bool,
        auth: Option<Secret>,
    ) -> Result<()> {
        let fetch_args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            remote_url,
            refspec,
        ];
        let out = if direct_write {
            self.output_with_auth(&fetch_args, auth).await?
        } else {
            self.output(&fetch_args).await?
        };
        if !out.status.success() {
            bail!("direct read-back fetch failed");
        }
        Ok(())
    }

    pub(crate) async fn run_bytes(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        gitcmd::run(self.git().args(args), Input::Bytes(input)).await
    }

    /// Import only objects reachable from a materialized facet commit. This keeps the isolated
    /// push repository free of alternates while still repairing thin packs against visible data.
    async fn import_facet_commits(
        &self,
        facets_repo: &Path,
        tips: &std::collections::BTreeSet<&str>,
    ) -> Result<()> {
        // Let Git write the pack and its index directly into the isolated repository.
        // Buffering all advertised histories in memory would scale with repository size.
        // The command runs in the isolated repository: `pack-objects` creates its temporary
        // files in its own object directory, then renames them to the destination. Run from the
        // facets repository, that rename fails with EXDEV when the cache is a separate volume.
        // The facets objects are an alternate of this one process only, never written to
        // `objects/info/alternates` (SEC-03).
        let facets_objects = std::env::join_paths([facets_repo.join("objects")])
            .context("facets path not usable as an alternate")?;
        let mut revisions = String::new();
        for tip in tips {
            if !is_commit_id(tip) {
                bail!("invalid projected tip");
            }
            revisions.push_str(tip);
            revisions.push('\n');
        }
        gitcmd::run(
            gitcmd::git_command(&self.dir, None)
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", facets_objects)
                .args(["pack-objects", "--revs", "-q"])
                .arg(self.dir.join("objects/pack/pack")),
            Input::Bytes(revisions.as_bytes()),
        )
        .await
        .context("importing visible facet pack")?;
        Ok(())
    }

    /// `git` using the temporary replay index.
    pub(crate) async fn run_index(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        let mut cmd = self.git();
        cmd.env("GIT_INDEX_FILE", self.dir.join("index-replay"))
            .args(args);
        gitcmd::run(&mut cmd, Input::Bytes(input)).await
    }

    /// The second repo reads the first repo's objects (`objects/info/alternates`), with no
    /// transfer and no `file` protocol (SEC-21).
    fn borrow_objects_of(&self, other: &Work) -> Result<()> {
        self.borrow_objects_from_path(&other.dir.join("objects"))
    }

    /// Borrow objects from the gateway's private reference repository. This is used only by the
    /// replay repository, never by the client-facing push repository.
    fn borrow_objects_from_path(&self, objects: &Path) -> Result<()> {
        let mut line = objects
            .to_str()
            .context("non-UTF-8 temporary repo path")?
            .to_string();
        line.push('\n');
        use std::fs::OpenOptions;
        use std::io::Write;
        let mut alternates = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("objects/info/alternates"))?;
        alternates.write_all(line.as_bytes())?;
        Ok(())
    }

    /// Authorize every path on every parent edge, including reverted and renamed paths.
    /// A zero net diff requires an admin to delete even when the touched union is nonempty.
    /// For rewrites, compare the complete raw delta stream (including commit boundaries)
    /// with the caller's projection. A simplified commit or masked path fails closed.
    async fn can_remove_range(
        &self,
        policy: &crate::proxy::MainPolicySnapshot,
        head: &str,
        rewrite_views: Option<(&str, &str)>,
    ) -> Result<bool> {
        let anchors = self
            .run(&["merge-base", "--all", &policy.main_head, head])
            .await?;
        let anchor = anchors.trim();
        if !is_commit_id(anchor) {
            return Ok(false);
        }
        let range = format!("{anchor}..{head}");
        let paths = self
            .run(&[
                "log",
                "--format=",
                "--name-only",
                "--no-renames",
                "-m",
                "--root",
                "-z",
                &range,
            ])
            .await?;
        let writable =
            |path: &str| policy.acl.file_role(&policy.person, path) >= Some(acl::Role::Write);
        if paths
            .split_terminator('\0')
            .any(|p| !writable(p) || (rewrite_views.is_some() && needs_text(p)))
        {
            return Ok(false);
        }
        if let Some((main_view, old_view)) = rewrite_views {
            let visible = format!("{main_view}..{old_view}");
            let full = self.range_deltas(&range).await?;
            return Ok(full == self.range_deltas(&visible).await?);
        }
        if paths.is_empty() {
            return Ok(false);
        }
        let diff = self
            .output(&["diff", "--quiet", "--no-renames", anchor, head, "--"])
            .await?;
        Ok(diff.status.code() == Some(1))
    }

    async fn range_deltas(&self, range: &str) -> Result<Vec<u8>> {
        self.run_bytes(
            &[
                "log",
                "--topo-order",
                "--format=%x00",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "-m",
                "--root",
                "-z",
                range,
            ],
            b"",
        )
        .await
    }

    /// Replays pushed commits onto `head`'s full tree: each commit keeps its dates and message,
    /// takes `identity` as author and committer, and gets its replayed parent's tree modified
    /// only by its own changes; the first commit has `head` as its sole parent. The first
    /// `published` commits are already upstream and keep their author. Deletions run first (a
    /// file replaced by a directory or vice versa); a file colliding with an existing directory
    /// (or vice versa) fails replay instead of overwriting content from H.
    async fn replay_on(
        &self,
        head: &str,
        pushed: &[PushCommit],
        published: usize,
        identity: &str,
    ) -> Result<Replayed> {
        self.run_index(&["read-tree", head], b"")
            .await
            .context("reading H tree")?;
        let listing = self.run_index(&["ls-files", "-z"], b"").await?;
        let mut tree = PathSet::default();
        for path in listing.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            tree.insert(&String::from_utf8_lossy(path));
        }
        let mut parent = head.to_string();
        let mut view_tip = String::new();
        let mut author_rewritten = false;
        for (position, c) in pushed.iter().enumerate() {
            let mut list = Vec::new();
            for ch in c.changes.iter().filter(|ch| ch.new.is_none()) {
                tree.remove(&ch.path);
                list.extend_from_slice(format!("0 {ZERO_ID}\t{}", ch.path).as_bytes());
                list.push(0);
            }
            for ch in &c.changes {
                if let Some(e) = &ch.new {
                    if tree.conflicts(&ch.path) {
                        bail!("replay: {} conflicts with a folder or file in H", ch.path);
                    }
                    tree.insert(&ch.path);
                    list.extend_from_slice(
                        format!("{:o} {}\t{}", e.mode, e.oid, ch.path).as_bytes(),
                    );
                    list.push(0);
                }
            }
            if !list.is_empty() {
                self.run_index(&["update-index", "-z", "--index-info"], &list)
                    .await
                    .context("replaying changes")?;
            }
            let tree = self.run_index(&["write-tree"], b"").await?;
            let tree = String::from_utf8(tree)?.trim().to_string();
            let raw = self.run_bytes(&["cat-file", "commit", &c.id], b"").await?;
            let identity = (position >= published).then_some(identity);
            let (object, changed) = rewrite_commit(&raw, &tree, &parent, identity)?;
            let id = self
                .run_bytes(&["hash-object", "-t", "commit", "-w", "--stdin"], &object)
                .await?;
            parent = String::from_utf8(id)?.trim().to_string();
            // The pusher's view of a rewritten commit is the pushed commit with the same rewrite,
            // on top of the view of the previous one.
            let view_parent = if author_rewritten {
                view_tip
            } else {
                commit_header(&raw, "parent").unwrap_or_default().to_owned()
            };
            author_rewritten |= changed;
            view_tip = if author_rewritten {
                let view_tree = commit_header(&raw, "tree").context("commit tree missing")?;
                commit_id(&rewrite_commit(&raw, view_tree, &view_parent, identity)?.0)
            } else {
                c.id.clone()
            };
        }
        Ok(Replayed {
            tip: parent,
            view_tip,
            author_rewritten,
        })
    }

    /// Indexes the received packfile: objects validated (`--strict`, including links), size bounded.
    async fn index_pack(&self, pack: &PackFile, max_bytes: u64) -> Result<()> {
        let max = format!("--max-input-size={max_bytes}");
        let file = pack.open()?;
        gitcmd::run(
            self.git()
                .args(["index-pack", "--stdin", "--fix-thin", "--strict", &max]),
            Input::File(file),
        )
        .await
        .context("unreadable received pack")?;
        Ok(())
    }

    /// Every object reachable from `new` (outside view `base`) is present (SEC-03).
    async fn is_complete(&self, new: &str, base: Option<&str>) -> Result<bool> {
        let not_base = base.map(|b| format!("^{b}"));
        let mut args = vec!["rev-list", "--objects", "--missing=print", new];
        if let Some(nb) = &not_base {
            args.push(nb);
        }
        let out = gitcmd::output(self.git().args(&args), Input::None).await?;
        if !out.status.success() {
            return Ok(false);
        }
        Ok(!out
            .stdout
            .split(|b| *b == b'\n')
            .any(|l| l.first() == Some(&b'?')))
    }

    /// All these objects are present in this repo (without alternates).
    async fn all_present(&self, oids: &[&str]) -> Result<bool> {
        if oids.is_empty() {
            return Ok(true);
        }
        let sizes = self.sizes(oids).await;
        Ok(sizes.is_ok_and(|s| oids.iter().all(|o| s.contains_key(*o))))
    }

    async fn object_type(&self, id: &str) -> Option<String> {
        self.run(&["cat-file", "-t", id])
            .await
            .ok()
            .map(|t| t.trim().to_string())
    }

    /// Relates a read-back tip using only objects already synchronized into the local
    /// reference repository. The replay repository borrows those objects through alternates, so
    /// this check never performs a second network fetch or uses a shallow boundary.
    async fn relate_direct(&self, g: &str, base: &str, tip: &str) -> Result<Observed> {
        if g == base {
            return Ok(Observed::Base);
        }
        // A tip older than the checked base, or a rollback that is not connected to it, is not a
        // proof of either outcome. Test this before the bounded forward walk because X..G is
        // empty for an ancestor.
        if self.is_ancestor(g, base).await? {
            return Ok(Observed::Unknown);
        }
        if !self.is_ancestor(base, g).await? {
            return Ok(Observed::Unknown);
        }
        // A merge can be descended from X through one parent while another parent forked below
        // X. Such a history does not prove a linear outcome for this push.
        let parents = self.run(&["rev-list", "--parents", "-n", "1", g]).await?;
        let mut parents = parents.split_whitespace();
        let _ = parents.next();
        for parent in parents {
            if !self.is_ancestor(base, parent).await? {
                return Ok(Observed::Unknown);
            }
        }
        let max_count = format!("--max-count={}", ANCESTRY_MAX_COMMITS + 1);
        let count = self
            .run(&["rev-list", "--count", &max_count, &format!("{base}..{g}")])
            .await?;
        let count = count
            .trim()
            .parse::<usize>()
            .context("invalid local ancestry count")?;
        if count > ANCESTRY_MAX_COMMITS {
            return Ok(Observed::Unknown);
        }
        if self.range_bytes(base, g).await? > ANCESTRY_MAX_BYTES {
            return Ok(Observed::Unknown);
        }
        if self.is_ancestor(tip, g).await? {
            Ok(Observed::Descendant)
        } else {
            Ok(Observed::Moved)
        }
    }

    async fn relate_direct_rewrite(&self, g: &str, base: &str, tip: &str) -> Result<Observed> {
        if g == tip {
            return Ok(Observed::Tip);
        }
        if self.is_ancestor(tip, g).await? {
            if self.is_bounded_descendant(tip, g).await? {
                return Ok(Observed::Descendant);
            }
            // A positive ancestry proof beyond the bounded read-back window means the
            // commit may have landed, but we cannot classify it safely as a descendant.
            return Ok(Observed::Unknown);
        }
        if g == base {
            return Ok(Observed::Base);
        }
        Ok(Observed::Moved)
    }

    async fn is_ancestor(&self, a: &str, b: &str) -> Result<bool> {
        let out = gitcmd::output(
            self.git().args(["merge-base", "--is-ancestor", a, b]),
            Input::None,
        )
        .await?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!("git merge-base failed"),
        }
    }

    async fn is_bounded_descendant(&self, base: &str, tip: &str) -> Result<bool> {
        if !self.is_ancestor(base, tip).await? {
            return Ok(false);
        }
        let max = format!("--max-count={}", ANCESTRY_MAX_COMMITS + 1);
        let count = self
            .run(&["rev-list", "--count", &max, &format!("{base}..{tip}")])
            .await?
            .trim()
            .parse::<usize>()
            .context("invalid ancestry count")?;
        Ok(count <= ANCESTRY_MAX_COMMITS
            && self.range_bytes(base, tip).await? <= ANCESTRY_MAX_BYTES)
    }

    /// Sum the unpacked sizes of every object reachable in the ancestry range.
    async fn range_bytes(&self, base: &str, tip: &str) -> Result<u64> {
        let range = format!("{base}..{tip}");
        let out = self
            .run_bytes(&["rev-list", "--objects", &range], b"")
            .await?;
        let text = String::from_utf8_lossy(&out);
        let oids: Vec<&str> = text
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        let sizes = self.sizes(&oids).await?;
        sizes.values().try_fold(0u64, |total, size| {
            total
                .checked_add(*size)
                .context("ancestry object size overflow")
        })
    }

    /// Changes in `commit` relative to `parent` (or the empty tree).
    pub(crate) async fn changes(&self, parent: Option<&str>, commit: &str) -> Result<Vec<Change>> {
        let mut args = vec![
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-commit-id",
            "--raw",
        ];
        match parent {
            Some(p) => {
                args.push(p);
                args.push(commit);
            }
            None => {
                args.push("--root");
                args.push(commit);
            }
        }
        let out = self.run_bytes(&args, b"").await?;
        let raw = parse_raw_diff(&out)?;
        // Sizes in a single `cat-file --batch-check`.
        let mut oids: Vec<&str> = Vec::new();
        for d in &raw {
            for (mode, oid) in [(d.old_mode, &d.old_oid), (d.new_mode, &d.new_oid)] {
                if mode != 0 && mode != MODE_GITLINK && oid != ZERO_ID {
                    oids.push(oid);
                }
            }
        }
        let sizes = self.sizes(&oids).await?;
        let mut changes = Vec::with_capacity(raw.len());
        for d in raw {
            let old = self
                .entry(d.old_mode, &d.old_oid, &sizes, Some(&d.path))
                .await?;
            let new = self
                .entry(d.new_mode, &d.new_oid, &sizes, Some(&d.path))
                .await?;
            changes.push(Change {
                path: d.path,
                old,
                new,
            });
        }
        Ok(changes)
    }

    async fn entry(
        &self,
        mode: u32,
        oid: &str,
        sizes: &HashMap<String, u64>,
        text_of: Option<&str>,
    ) -> Result<Option<Entry>> {
        if mode == 0 {
            return Ok(None);
        }
        // Fail closed: an object with unknown size is treated as missing.
        let size = match sizes.get(oid) {
            Some(n) => *n,
            None if mode == MODE_GITLINK => 0,
            None => bail!("object missing from pack"),
        };
        let text = match text_of {
            Some(path)
                if (needs_text(path) && mode != MODE_GITLINK && size <= MAX_RIGHTS_FILE_BYTES)
                    || (mode == MODE_SYMLINK && size <= MAX_TARGET_BYTES as u64) =>
            {
                let bytes = self.run_bytes(&["cat-file", "blob", oid], b"").await?;
                String::from_utf8(bytes).ok()
            }
            _ => None,
        };
        Ok(Some(Entry {
            mode,
            oid: oid.to_string(),
            size,
            text,
        }))
    }

    /// Symbolic links (with their target) and submodules of the full tree of `commit`, and the
    /// symbolic link policy of its own root `.permissions`.
    pub(crate) async fn upstream_links(&self, commit: &str) -> Result<UpstreamLinks> {
        let listing = self
            .run_bytes(&["ls-tree", "-r", "-z", commit], b"")
            .await?;
        let mut links = UpstreamLinks::default();
        let mut targets: Vec<(String, String)> = Vec::new();
        for row in listing.split(|b| *b == 0).filter(|row| !row.is_empty()) {
            // "<mode> <type> <oid>\t<path>"
            let tab = row
                .iter()
                .position(|b| *b == b'\t')
                .context("unreadable tree listing")?;
            let (meta, path) = (&row[..tab], &row[tab + 1..]);
            let regular = meta.starts_with(b"100");
            if regular && path != b".permissions" {
                continue;
            }
            let oid = std::str::from_utf8(meta)?
                .rsplit(' ')
                .next()
                .context("unreadable tree listing")?;
            let Ok(path) = std::str::from_utf8(path) else {
                // Pushed paths and link targets are UTF-8, so this entry is unreachable. Decoded
                // lossily, two names could become one, or name a path that does not exist.
                continue;
            };
            let path = path.to_string();
            if regular {
                let text = self.blob_upto(oid, MAX_RIGHTS_FILE_BYTES).await?;
                links.policy = text
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .and_then(|text| acl::parse_permissions(&path, &text).ok()?.symlinks)
                    .unwrap_or_default();
            } else if meta.starts_with(b"120000 ") {
                targets.push((path, oid.to_string()));
            } else {
                links.nodes.insert(path, Node::Other);
            }
        }
        let oids: Vec<&str> = targets.iter().map(|(_, oid)| oid.as_str()).collect();
        let contents = self.small_blobs(&oids, MAX_TARGET_BYTES as u64).await?;
        for (path, oid) in targets {
            let node = Node::Link(contents.get(&oid).cloned());
            links.nodes.insert(path, node);
        }
        Ok(links)
    }

    /// Content of a blob, or `None` above `max` bytes.
    async fn blob_upto(&self, oid: &str, max: u64) -> Result<Option<Vec<u8>>> {
        Ok(self.small_blobs(&[oid], max).await?.remove(oid))
    }

    /// Contents of the blobs of at most `max` bytes, in a single `cat-file --batch`.
    async fn small_blobs(&self, oids: &[&str], max: u64) -> Result<HashMap<String, Vec<u8>>> {
        let sizes = self.sizes(oids).await?;
        let mut input = String::new();
        for (oid, _) in sizes.iter().filter(|(_, size)| **size <= max) {
            input.push_str(oid);
            input.push('\n');
        }
        let mut contents = HashMap::new();
        if input.is_empty() {
            return Ok(contents);
        }
        let out = self
            .run_bytes(&["cat-file", "--batch"], input.as_bytes())
            .await?;
        // "<oid> blob <size>\n<content>\n", repeated.
        let mut rest = out.as_slice();
        while !rest.is_empty() {
            let end = rest
                .iter()
                .position(|b| *b == b'\n')
                .context("unreadable object")?;
            let header = std::str::from_utf8(&rest[..end])?;
            let mut fields = header.split(' ');
            let (Some(oid), Some("blob"), Some(size)) =
                (fields.next(), fields.next(), fields.next())
            else {
                bail!("unreadable object");
            };
            let size: usize = size.parse().context("unreadable size")?;
            let body = &rest[end + 1..];
            anyhow::ensure!(body.len() > size, "truncated object");
            contents.insert(oid.to_string(), body[..size].to_vec());
            rest = &body[size + 1..];
        }
        Ok(contents)
    }

    async fn sizes(&self, oids: &[&str]) -> Result<HashMap<String, u64>> {
        let mut sizes = HashMap::new();
        if oids.is_empty() {
            return Ok(sizes);
        }
        let mut input = String::new();
        for o in oids {
            input.push_str(o);
            input.push('\n');
        }
        let out = self
            .run_bytes(&["cat-file", "--batch-check"], input.as_bytes())
            .await?;
        for line in String::from_utf8_lossy(&out).lines() {
            // "<oid> <type> <size>"; "<oid> missing": fail closed.
            let mut f = line.split(' ');
            match (f.next(), f.next(), f.next()) {
                (Some(oid), Some(_), Some(size)) => {
                    let n = size.parse().context("unreadable size")?;
                    sizes.insert(oid.to_string(), n);
                }
                _ => bail!("object missing from pack"),
            }
        }
        Ok(sizes)
    }
}

/// Files in a tree and file count under each directory, to reject a file replacing a directory
/// (or vice versa) during replay.
#[derive(Default)]
struct PathSet {
    files: std::collections::HashSet<String>,
    dirs: HashMap<String, usize>,
}

impl PathSet {
    fn parents(path: &str) -> impl Iterator<Item = &str> {
        path.match_indices('/').map(move |(i, _)| &path[..i])
    }

    fn insert(&mut self, path: &str) {
        if self.files.insert(path.to_string()) {
            for d in Self::parents(path) {
                *self.dirs.entry(d.to_string()).or_default() += 1;
            }
        }
    }

    fn remove(&mut self, path: &str) {
        if self.files.remove(path) {
            for d in Self::parents(path) {
                if let Some(n) = self.dirs.get_mut(d) {
                    *n -= 1;
                    if *n == 0 {
                        self.dirs.remove(d);
                    }
                }
            }
        }
    }

    /// `path` is a directory, or one of its parent directories is a file.
    fn conflicts(&self, path: &str) -> bool {
        self.dirs.contains_key(path) || Self::parents(path).any(|d| self.files.contains(d))
    }
}

/// Result of [`Work::replay_on`].
struct Replayed {
    /// Upstream tip.
    tip: String,
    /// What the pusher's view of `tip` should be: the pushed tip, or its copy with the rewritten
    /// authors.
    view_tip: String,
    /// At least one commit declared another author or committer than the pusher.
    author_rewritten: bool,
}

/// Value of the first `name` header of commit object `raw`.
fn commit_header<'a>(raw: &'a [u8], name: &str) -> Option<&'a str> {
    raw.split(|byte| *byte == b'\n')
        .take_while(|line| !line.is_empty())
        .find_map(|line| {
            line.strip_prefix(name.as_bytes())?
                .strip_prefix(b" ")
                .and_then(|value| std::str::from_utf8(value).ok())
        })
}

/// Git id of commit object `raw`, without writing it.
fn commit_id(raw: &[u8]) -> String {
    let mut sha = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
    sha.update(format!("commit {}\0", raw.len()).as_bytes());
    sha.update(raw);
    let id = sha.finish();
    id.as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Commit object `raw` with a different tree and a single parent. `identity` (`Name <email>`)
/// replaces the author and the committer, each keeping its own timestamp and timezone; the
/// returned boolean says whether one of them changed. Encoding and message are unchanged, other
/// headers (signatures included) are dropped.
fn rewrite_commit(
    raw: &[u8],
    tree: &str,
    parent: &str,
    identity: Option<&str>,
) -> Result<(Vec<u8>, bool)> {
    let separator = raw
        .windows(2)
        .position(|window| window == b"\n\n")
        .context("commit header separator missing")?;
    let headers = &raw[..separator];
    let message = &raw[separator + 2..];
    let mut out = format!("tree {tree}\nparent {parent}\n").into_bytes();
    let mut current_allowed = false;
    let mut author_rewritten = false;
    for line in headers.split(|byte| *byte == b'\n') {
        if line.first() == Some(&b' ') {
            if current_allowed {
                out.extend_from_slice(line);
                out.push(b'\n');
            }
            continue;
        }
        let Some(separator) = line.iter().position(|byte| *byte == b' ') else {
            continue;
        };
        let name = &line[..separator];
        if let (Some(identity), b"author" | b"committer") = (identity, name) {
            let (declared, date) = author::split_identity(&line[separator + 1..])?;
            author_rewritten |= declared != identity.as_bytes();
            current_allowed = false;
            out.extend_from_slice(&[name, identity.as_bytes(), date].join(&b' '));
            out.push(b'\n');
            continue;
        }
        current_allowed = matches!(name, b"author" | b"committer" | b"encoding");
        if current_allowed {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
    out.extend_from_slice(b"\n");
    out.extend_from_slice(message);
    Ok((out, author_rewritten))
}

/// One line of `git diff-tree --raw -z`.
#[derive(Debug, PartialEq, Eq)]
struct RawDiff {
    old_mode: u32,
    new_mode: u32,
    old_oid: String,
    new_oid: String,
    path: String,
}

/// Parses `:<mode> <mode> <id> <id> <status>\0<path>\0…` (without rename detection).
fn parse_raw_diff(out: &[u8]) -> Result<Vec<RawDiff>> {
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    let mut diffs = Vec::new();
    while let Some(meta) = fields.next() {
        let meta = std::str::from_utf8(meta).context("non-UTF-8 diff-tree output")?;
        let meta = meta
            .strip_prefix(':')
            .context("unexpected diff-tree output")?;
        let parts: Vec<&str> = meta.split(' ').collect();
        if parts.len() != 5 {
            bail!("unexpected diff-tree output: {meta}");
        }
        let mode = |s: &str| u32::from_str_radix(s, 8).context("unreadable mode");
        let path = fields.next().context("missing path")?;
        let path =
            String::from_utf8(path.to_vec()).map_err(|_| anyhow::anyhow!("non-UTF-8 path"))?;
        diffs.push(RawDiff {
            old_mode: mode(parts[0])?,
            new_mode: mode(parts[1])?,
            old_oid: parts[2].to_string(),
            new_oid: parts[3].to_string(),
            path,
        });
    }
    Ok(diffs)
}
#[cfg(test)]
mod tests {
    use super::*;
    use gitacl_core::MAX_BRANCH_NAME_BYTES;

    const BASE: &str = "1111111111111111111111111111111111111111";
    const TIP: &str = "2222222222222222222222222222222222222222";
    const OTHER: &str = "3333333333333333333333333333333333333333";

    // ---- Keepalive packets during a push (#85).

    fn main_outcome(report: bool) -> Outcome {
        Outcome {
            sideband: true,
            report,
            refs: vec!["refs/heads/main".into()],
        }
    }

    /// Band 1 payload (the status report) and band 2 lines of a sideband response; panics on
    /// any other band or framing.
    fn demux(body: &[u8]) -> (Vec<String>, Vec<String>, usize) {
        let (mut band1, mut band2, mut keepalives) = (Vec::new(), Vec::new(), 0);
        for p in pktline::parse(body).unwrap() {
            match p {
                pktline::Pkt::Data([1]) => keepalives += 1,
                pktline::Pkt::Data([1, rest @ ..]) => band1.extend_from_slice(rest),
                pktline::Pkt::Data([2, rest @ ..]) => {
                    band2.push(String::from_utf8_lossy(rest).trim_end().to_string())
                }
                pktline::Pkt::Flush => {}
                other => panic!("unexpected packet {other:?}"),
            }
        }
        let status = pktline::parse(&band1)
            .unwrap()
            .into_iter()
            .filter_map(|p| match p {
                pktline::Pkt::Data(d) => Some(String::from_utf8_lossy(d).trim_end().to_string()),
                _ => None,
            })
            .collect();
        (status, band2, keepalives)
    }

    /// Body of a streamed response, chunk by chunk with arrival times since `t0`.
    async fn stream_chunks(r: Response<Body>, t0: Instant) -> Vec<(Duration, Vec<u8>)> {
        use http_body_util::BodyExt;
        let mut body = r.into_body();
        let mut out = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(d) = frame.unwrap().into_data() {
                out.push((t0.elapsed(), d.to_vec()));
            }
        }
        out
    }

    /// A processing longer than the interval gives keepalive packets at once and then at the
    /// interval, then the status unchanged: accepted (with its warning), refused, unknown.
    #[tokio::test]
    async fn keepalives_pace_a_long_push_then_its_status() {
        let every = Duration::from_millis(200);
        let cases = [
            (
                Finished::Report {
                    messages: vec![VIEW_DIFFERS.to_string()],
                    status: Ok(()),
                },
                vec!["unpack ok", "ok refs/heads/main"],
                vec![VIEW_DIFFERS],
            ),
            (
                Finished::refused(&[Refusal::new("refs/heads/main", Code::FastForward)]),
                vec!["unpack ok", "ng refs/heads/main fetch first"],
                vec![],
            ),
            (
                Finished::unknown(outcome_unknown("main")),
                vec!["unpack ok", "ng refs/heads/main push outcome unknown"],
                vec![OUTCOME_UNKNOWN],
            ),
        ];
        for (done, status, messages) in cases {
            let expected_whole = done_bytes(&done);
            let t0 = Instant::now();
            let task = PushTask::spawn(async move {
                tokio::time::sleep(Duration::from_millis(900)).await;
                done
            });
            let r = Streamed::response(task, every, main_outcome(true), t0);
            assert_eq!(r.status(), StatusCode::OK);
            assert_eq!(
                r.headers()[header::CONTENT_TYPE],
                "application/x-git-receive-pack-result"
            );
            let got = stream_chunks(r, t0).await;
            let (last, keepalives) = got.split_last().unwrap();
            assert!((4..=6).contains(&keepalives.len()), "{got:?}");
            for (i, (at, data)) in keepalives.iter().enumerate() {
                assert_eq!(data.as_slice(), KEEPALIVE);
                let due = every * i as u32;
                assert!(
                    *at >= due && *at < due + Duration::from_millis(150),
                    "{i}: {at:?}"
                );
            }
            // The status is the one a whole response carries, after the keepalives.
            assert_eq!(last.1, expected_whole);
            let all: Vec<u8> = got.iter().flat_map(|(_, d)| d.clone()).collect();
            let (st, band2, n) = demux(&all);
            assert_eq!(st, status);
            if let Some(first) = messages.first() {
                // Refusals render their own lines; the other cases have fixed ones.
                assert_eq!(band2, vec![first.to_string()]);
            }
            assert_eq!(n, keepalives.len());
        }
    }

    /// Body of the whole response for `done` (side-band-64k, report-status).
    fn done_bytes(done: &Finished) -> Vec<u8> {
        match done {
            Finished::Report { messages, status } => main_outcome(true).result(messages, *status),
            Finished::Http { .. } | Finished::Failed => unreachable!(),
        }
    }

    /// Every error response decided after the body was read, once the response has started:
    /// `ng` with the same fixed message (git prints `! [remote rejected] main -> main (...)` and
    /// exits with 1), a fatal band-3 error without status report, never `ok`; the request and
    /// `push.receive` keep the outcome of the HTTP status.
    #[tokio::test]
    async fn errors_after_the_start_are_failed_git_statuses() {
        use crate::proxy::{bad_gateway, unavailable};
        let errors = [
            (
                bad_gateway(),
                "git-acl: Git server unavailable",
                PhaseOutcome::Error,
            ),
            (
                unavailable(),
                "git-acl: access rules unavailable",
                PhaseOutcome::Error,
            ),
            (
                text(
                    StatusCode::FORBIDDEN,
                    "git-acl: no access to this repository",
                ),
                "git-acl: no access to this repository",
                PhaseOutcome::Refused,
            ),
            (
                text(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "git-acl: rules not compilable",
                ),
                "git-acl: rules not compilable",
                PhaseOutcome::Error,
            ),
            (
                text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: view unavailable: contact a repository admin",
                ),
                "git-acl: view unavailable: contact a repository admin",
                PhaseOutcome::Error,
            ),
            (
                text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: non-linear history on main: history cutoff unsafe",
                ),
                "git-acl: non-linear history on main: history cutoff unsafe",
                PhaseOutcome::Error,
            ),
            // Anything that is not one fixed line of this crate is never relayed.
            (
                text(
                    StatusCode::BAD_GATEWAY,
                    "remote: SECRET path rh/direction\nmore",
                ),
                STREAM_ERROR_FALLBACK,
                PhaseOutcome::Error,
            ),
            (
                text(
                    StatusCode::BAD_GATEWAY,
                    &format!("git-acl: {}", "x".repeat(300)),
                ),
                STREAM_ERROR_FALLBACK,
                PhaseOutcome::Error,
            ),
        ];
        for (resp, msg, outcome) in errors {
            let status = resp.status();
            let done = Finished::http(resp).await;
            let (bytes, o) = done.streamed(&main_outcome(true));
            assert_eq!(o, outcome, "{status}");
            let (st, band2, _) = demux(&bytes);
            assert_eq!(
                st,
                vec!["unpack ok".to_string(), format!("ng refs/heads/main {msg}")]
            );
            assert!(band2.is_empty());
            // Without report-status: a fatal error on band 3, which makes git fail.
            let done = Finished::http(text(status, msg)).await;
            let (bytes, _) = done.streamed(&main_outcome(false));
            let mut expected = Vec::new();
            pktline::push_data(&mut expected, format!("\u{3}{msg}\n").as_bytes());
            assert_eq!(bytes, expected);
        }
        // A processing task that panicked: the write may have been attempted, outcome unknown,
        // counted as an error.
        let task = PushTask::spawn(async { panic!("boom") });
        let (bytes, o) = task.await.streamed(&main_outcome(true));
        assert_eq!(o, PhaseOutcome::Error);
        let (st, band2, _) = demux(&bytes);
        assert_eq!(st[1], "ng refs/heads/main push outcome unknown");
        assert_eq!(band2, vec![OUTCOME_UNKNOWN.to_string()]);
    }

    #[test]
    fn streamed_git_reports_have_truthful_phase_outcomes() {
        let outcome = main_outcome(true);
        let (_, accepted) = Finished::Report {
            messages: vec![],
            status: Ok(()),
        }
        .streamed(&outcome);
        let (_, refused) = Finished::refused(&[Refusal::new("refs/heads/main", Code::FastForward)])
            .streamed(&outcome);
        let (_, unknown) = Finished::unknown(outcome_unknown("main")).streamed(&outcome);
        assert_eq!(accepted, PhaseOutcome::Ok);
        assert_eq!(refused, PhaseOutcome::Refused);
        assert_eq!(unknown, PhaseOutcome::Error);
    }

    #[cfg(feature = "telemetry")]
    mod telemetry_tests {
        include!("tests/push_telemetry.rs");
    }

    /// The keepalive packet is the one Git sends: an empty packet on band 1.
    #[test]
    fn keepalive_packet_is_gits() {
        assert_eq!(KEEPALIVE, b"0005\x01");
        assert_eq!(
            pktline::parse(KEEPALIVE).unwrap(),
            vec![pktline::Pkt::Data(&[1])]
        );
    }

    /// Dropping the streamed response (client gone, end of the shutdown drain) aborts the
    /// processing: its future is dropped, and no status was sent.
    #[tokio::test]
    async fn dropped_response_aborts_the_processing() {
        struct Flag(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Flag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Flag(dropped.clone());
        let task = PushTask::spawn(async move {
            let _flag = flag;
            tokio::time::sleep(Duration::from_secs(60)).await;
            Finished::unknown(outcome_unknown("main"))
        });
        let r = Streamed::response(
            task,
            Duration::from_millis(50),
            main_outcome(true),
            Instant::now(),
        );
        let mut body = r.into_body();
        use http_body_util::BodyExt;
        let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(first.as_ref(), KEEPALIVE);
        drop(body);
        for _ in 0..50 {
            if dropped.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(dropped.load(Ordering::SeqCst));
    }

    /// #85: once the upstream write has started, a dropped response no longer stops the
    /// processing: it runs to its outcome, logs it with fixed text and the workspace, and only
    /// then releases its push permit.
    #[tokio::test]
    async fn dropped_response_after_the_write_started_runs_to_its_outcome() {
        let (buf, _g) = capture_logs();
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = slots.clone().try_acquire_owned().unwrap();
        let task = PushTask::spawn_in("t1", async move {
            let _permit = permit;
            tokio::time::sleep(Duration::from_millis(100)).await;
            write_starting();
            tokio::time::sleep(Duration::from_millis(400)).await;
            Finished::Report {
                messages: vec![],
                status: Ok(()),
            }
        });
        let r = Streamed::response(
            task,
            Duration::from_millis(50),
            main_outcome(true),
            Instant::now(),
        );
        let mut body = r.into_body();
        use http_body_util::BodyExt;
        let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(first.as_ref(), KEEPALIVE);
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(body);
        // The write is under way: the permit is still held, the processing goes on.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(slots.available_permits(), 0);
        for _ in 0..100 {
            if slots.available_permits() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(slots.available_permits(), 1);
        let l = logs(&buf);
        assert!(
            l.contains("push response dropped after the upstream write started: processing continues to its outcome"),
            "{l}"
        );
        assert!(
            l.contains("push finished after its response was dropped")
                && l.contains("outcome=\"accepted\""),
            "{l}"
        );
    }

    /// Sets its flag when dropped: the end of a task's future (completed or aborted).
    struct Gone(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Gone {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn queued_timeout_has_fixed_http_and_streamed_forms() {
        let response = retry_later(StatusCode::SERVICE_UNAVAILABLE, TOO_MANY_QUEUED, 30);
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "30");
        let done = Finished::http(response).await;
        let (bytes, outcome) = done.streamed(&main_outcome(true));
        assert_eq!(outcome, PhaseOutcome::Error);
        let (status, messages, _) = demux(&bytes);
        assert_eq!(
            status,
            vec![
                "unpack ok".to_string(),
                format!("ng refs/heads/main {TOO_MANY_QUEUED}")
            ]
        );
        assert!(messages.is_empty());
    }

    /// Yields until `flag` is set (at most about 5 s).
    async fn until(flag: &std::sync::atomic::AtomicBool) {
        for _ in 0..500 {
            if flag.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never set");
    }

    /// #85: the response dropped at the very instant the upstream write starts. The task drops
    /// its own handle from inside its poll, so the drop happens while the task is running and
    /// cannot be stopped by the abort yet, exactly between its last check and the write call;
    /// then the other order. One decision only: either the cancellation wins and the write is
    /// never called, or the write wins and the task runs to its end and logs its outcome.
    /// Never a write then an abort, never neither.
    #[tokio::test]
    async fn response_dropped_as_the_write_starts_one_side_wins() {
        for drop_first in [true, false] {
            let (buf, _g) = capture_logs();
            let slots = Arc::new(tokio::sync::Semaphore::new(1));
            let permit = slots.clone().try_acquire_owned().unwrap();
            let handle: Arc<std::sync::Mutex<Option<PushTask>>> = Arc::default();
            let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let wrote = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (h, g, w, e) = (handle.clone(), gone.clone(), wrote.clone(), ended.clone());
            let task = PushTask::spawn_in("t1", async move {
                let _permit = permit;
                let _gone = Gone(g);
                // Client gone now, from this very poll: the abort cannot land before the next
                // await.
                let leave = || drop(h.lock().unwrap().take());
                if drop_first {
                    leave();
                }
                // Same decision as `run_push` just before the write call.
                if !write_starting() {
                    return std::future::pending().await;
                }
                w.store(true, Ordering::SeqCst);
                if !drop_first {
                    leave();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
                e.store(true, Ordering::SeqCst);
                Finished::Report {
                    messages: vec![],
                    status: Ok(()),
                }
            });
            *handle.lock().unwrap() = Some(task);
            until(&gone).await;
            let l = logs(&buf);
            if drop_first {
                assert!(
                    !wrote.load(Ordering::SeqCst),
                    "write called after the abort: {l}"
                );
            } else {
                assert!(wrote.load(Ordering::SeqCst));
                assert!(ended.load(Ordering::SeqCst), "write aborted midway: {l}");
                assert!(
                    l.contains("push finished after its response was dropped")
                        && l.contains("outcome=\"accepted\""),
                    "{l}"
                );
            }
            until_permit(&slots).await;
        }
    }

    async fn until_permit(slots: &tokio::sync::Semaphore) {
        for _ in 0..500 {
            if slots.available_permits() == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("permit never released");
    }

    /// #85: a processing task that panics after its response was dropped during the write is
    /// logged with fixed text and the workspace (the panic message never reaches the logs), its
    /// end line says `outcome="unknown"`, and its permit comes back.
    #[tokio::test]
    async fn detached_task_panic_is_logged_and_releases_its_permit() {
        let (buf, _g) = capture_logs();
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = slots.clone().try_acquire_owned().unwrap();
        let (writing_tx, writing_rx) = tokio::sync::oneshot::channel::<()>();
        let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
        let task = PushTask::spawn_in("t1", async move {
            let _permit = permit;
            write_starting();
            let _ = writing_tx.send(());
            let _ = go_rx.await;
            panic!("boom from upstream text");
        });
        writing_rx.await.unwrap();
        drop(task);
        go_tx.send(()).unwrap();
        until_permit(&slots).await;
        let l = logs(&buf);
        let failed = l
            .lines()
            .find(|x| x.contains("push processing task failed: outcome unknown"))
            .unwrap_or_else(|| panic!("{l}"));
        assert!(
            failed.contains("ERROR") && failed.contains("error_kind=\"push_task_failed\""),
            "{failed}"
        );
        let end = l
            .lines()
            .find(|x| x.contains("push finished after its response was dropped"))
            .unwrap_or_else(|| panic!("{l}"));
        assert!(end.contains("outcome=\"unknown\""), "{end}");
        assert!(!l.contains("boom"), "{l}");
    }

    /// A real `git push` over HTTP through a streamed response: the keepalive packets are
    /// accepted without any output, the result is the one of the status (exit code and lines),
    /// and a stream cut before the status (shutdown deadline) fails the push.
    #[tokio::test(flavor = "multi_thread")]
    async fn real_git_client_accepts_keepalives() {
        let dir =
            std::env::temp_dir().join(format!("git-acl-keepalive-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("HOME", &dir)
                .env("GIT_TERMINAL_PROMPT", "0")
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}: {o:?}");
        };
        git(&["init", "-q", "-b", "main", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ]);
        let app = axum::Router::new()
            .route(
                "/{mode}/r.git/info/refs",
                axum::routing::get(|| async {
                    Response::builder()
                        .header(
                            header::CONTENT_TYPE,
                            "application/x-git-receive-pack-advertisement",
                        )
                        .body(Body::from(pktline::build_receive_advertisement(
                            "main", None,
                        )))
                        .unwrap()
                }),
            )
            .route(
                "/{mode}/r.git/git-receive-pack",
                axum::routing::post(
                    |axum::extract::Path(mode): axum::extract::Path<String>,
                     body: axum::body::Bytes| async move {
                        let req = pktline::parse_receive_request(&body).unwrap();
                        let outcome = Outcome {
                            sideband: req.has_cap("side-band-64k"),
                            // The no-report mode emulates a client/server negotiation without
                            // `report-status`, so the fatal side-band path is exercised by a real
                            // git client as well as by the packet-level test.
                            report: req.has_cap("report-status") && mode != "no-report",
                            refs: req.commands.iter().map(|c| c.name.clone()).collect(),
                        };
                        let cut_it = mode == "cut";
                        let task = PushTask::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(1300)).await;
                            match mode.as_str() {
                                "ok" => Finished::Report {
                                    messages: vec![],
                                    status: Ok(()),
                                },
                                "error" | "no-report" => {
                                    Finished::http(crate::proxy::bad_gateway()).await
                                }
                                _ => {
                                    // Never ends: the response is cut below.
                                    tokio::time::sleep(Duration::from_secs(3600)).await;
                                    Finished::unknown(outcome_unknown("main"))
                                }
                            }
                        });
                        let r = Streamed::response(
                            task,
                            Duration::from_millis(200),
                            outcome,
                            Instant::now(),
                        );
                        if cut_it {
                            // Stream whose connection is closed after 1 s of keepalives.
                            let (parts, body) = r.into_parts();
                            let stream = http_body_util::BodyStream::new(body);
                            let cut = futures_util_take(stream, Duration::from_secs(1));
                            return Response::from_parts(parts, Body::from_stream(cut));
                        }
                        r
                    },
                ),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await });
        let push = |mode: &'static str, dir: PathBuf| {
            tokio::task::spawn_blocking(move || {
                std::process::Command::new("git")
                    .args([
                        "push",
                        &format!("http://127.0.0.1:{port}/{mode}/r.git"),
                        "HEAD:refs/heads/main",
                    ])
                    .current_dir(&dir)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("HOME", &dir)
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .output()
                    .unwrap()
            })
        };
        let ok = push("ok", dir.clone()).await.unwrap();
        let err = String::from_utf8_lossy(&ok.stderr).to_string();
        assert!(ok.status.success(), "{err}");
        // Only git's own summary: no `remote:` line, no protocol complaint.
        assert!(
            !err.contains("remote:") && !err.contains("error") && !err.contains("fatal"),
            "{err}"
        );
        assert!(err.contains("HEAD -> main"), "{err}");
        let failed = push("error", dir.clone()).await.unwrap();
        let err = String::from_utf8_lossy(&failed.stderr).to_string();
        assert_eq!(failed.status.code(), Some(1), "{err}");
        assert!(
            err.contains("! [remote rejected] HEAD -> main (git-acl: Git server unavailable)"),
            "{err}"
        );
        let no_report = push("no-report", dir.clone()).await.unwrap();
        let err = String::from_utf8_lossy(&no_report.stderr).to_string();
        assert_eq!(no_report.status.code(), Some(1), "{err}");
        assert!(
            err.contains("fatal") && err.contains("git-acl: Git server unavailable"),
            "{err}"
        );
        let cut = push("cut", dir.clone()).await.unwrap();
        let err = String::from_utf8_lossy(&cut.stderr).to_string();
        // Same failure as a connection cut during a push without keepalive.
        assert_eq!(cut.status.code(), Some(1), "{err}");
        assert!(err.contains("unexpected disconnect"), "{err}");
        assert!(!err.contains("HEAD -> main"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Shutdown (#84, #85): during the drain, a push in progress keeps receiving keepalive
    /// packets; at the drain deadline the process ends (here, its runtime is dropped, as when
    /// `main` returns) and the response is cut without any status: the client never reads a
    /// success.
    #[test]
    fn shutdown_drain_keeps_sending_keepalives_then_cuts() {
        let (port_tx, port_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let server = std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let app = axum::Router::new().route(
                    "/push",
                    axum::routing::post(|| async {
                        let task = PushTask::spawn(async {
                            tokio::time::sleep(Duration::from_secs(3600)).await;
                            Finished::Report {
                                messages: vec![],
                                status: Ok(()),
                            }
                        });
                        Streamed::response(
                            task,
                            Duration::from_millis(100),
                            main_outcome(true),
                            Instant::now(),
                        )
                    }),
                );
                let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                port_tx.send(l.local_addr().unwrap().port()).unwrap();
                let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
                let server = axum::serve(l, app).with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                    let _ = stopping.send(());
                });
                crate::drain_bounded(
                    std::future::IntoFuture::into_future(server),
                    stopped,
                    Duration::from_millis(800),
                )
                .await
                .unwrap();
            });
            // `main` returns: the runtime and every connection task end with the process.
            drop(rt);
        });
        let port = port_rx.recv().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let mut r = reqwest::Client::new()
                .post(format!("http://127.0.0.1:{port}/push"))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200);
            let first = r.chunk().await.unwrap().unwrap();
            assert_eq!(first.as_ref(), KEEPALIVE);
            let signal = Instant::now();
            stop_tx.send(()).unwrap();
            let (mut during, mut body) = (0, Vec::new());
            let end = loop {
                match r.chunk().await {
                    Ok(Some(c)) => {
                        if signal.elapsed() < Duration::from_millis(750) {
                            during += 1;
                        }
                        body.extend_from_slice(&c);
                    }
                    Ok(None) => break "complete",
                    Err(_) => break "cut",
                }
            };
            let cut_after = signal.elapsed();
            assert_eq!(end, "cut", "the response must not end normally");
            assert!(during >= 5, "{during} keepalives during the drain");
            assert!(cut_after >= Duration::from_millis(800), "{cut_after:?}");
            assert!(cut_after < Duration::from_secs(5), "{cut_after:?}");
            // Nothing but keepalive packets: no status, so no success.
            assert!(
                body.chunks(KEEPALIVE.len()).all(|c| c == KEEPALIVE),
                "{body:?}"
            );
        });
        server.join().unwrap();
    }

    /// The frames of `body` for `after`, then an error that makes the server close the
    /// connection without ending the response (what a process exit does to a stream).
    fn futures_util_take(
        body: http_body_util::BodyStream<Body>,
        after: Duration,
    ) -> impl futures_core::Stream<Item = Result<axum::body::Bytes, std::io::Error>> {
        struct Take {
            body: http_body_util::BodyStream<Body>,
            deadline: Pin<Box<tokio::time::Sleep>>,
        }
        impl futures_core::Stream for Take {
            type Item = Result<axum::body::Bytes, std::io::Error>;
            fn poll_next(
                mut self: Pin<&mut Self>,
                cx: &mut TaskContext<'_>,
            ) -> Poll<Option<Self::Item>> {
                if self.deadline.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Some(Err(std::io::Error::other("cut"))));
                }
                match Pin::new(&mut self.body).poll_next(cx) {
                    Poll::Ready(Some(Ok(f))) => {
                        Poll::Ready(Some(Ok(f.into_data().unwrap_or_default())))
                    }
                    Poll::Ready(Some(Err(_))) | Poll::Ready(None) => Poll::Ready(None),
                    Poll::Pending => Poll::Pending,
                }
            }
        }
        Take {
            body,
            deadline: Box::pin(tokio::time::sleep(after)),
        }
    }

    /// #83, final decision table: write ok / failed (with or without an explicit upstream
    /// answer) × G = C, G below C, G = H, G past H without C, G not related (unreadable, older
    /// than H, beyond the bounds). Never a refusal while C may be upstream, never an
    /// acceptance without it.
    #[test]
    fn push_outcome_table() {
        use Observed::*;
        use PushOutcome::*;
        // (write ok, upstream answered, observed, expected)
        let cases = [
            (true, false, Tip, Accepted),
            (false, false, Tip, Accepted),
            (false, true, Tip, Accepted),
            (true, false, Descendant, Accepted),
            (false, false, Descendant, Accepted),
            (true, false, Base, PushOutcome::Unknown),
            (false, false, Base, PushOutcome::Unknown),
            (false, true, Base, Refused { head_moved: false }),
            (true, false, Moved, PushOutcome::Unknown),
            (false, false, Moved, Refused { head_moved: true }),
            (false, true, Moved, Refused { head_moved: true }),
            (true, false, Observed::Unknown, PushOutcome::Unknown),
            (false, false, Observed::Unknown, PushOutcome::Unknown),
            (false, true, Observed::Unknown, PushOutcome::Unknown),
        ];
        for (write_ok, answered, seen, want) in cases {
            assert_eq!(
                decide_outcome(write_ok, answered, seen),
                want,
                "write_ok={write_ok} answered={answered} seen={seen:?}"
            );
        }
    }

    #[test]
    fn read_back_stops_only_when_conclusive() {
        use Observed::*;
        for (write_ok, answered) in [(true, false), (false, false), (false, true)] {
            assert!(settles(Tip, write_ok, answered));
            assert!(settles(Descendant, write_ok, answered));
            assert!(settles(Moved, write_ok, answered));
            assert!(!settles(Unknown, write_ok, answered));
        }
        // G still on H: stale read after a write reported ok, or a write without an answer
        // that may still land: read again.
        assert!(!settles(Base, true, false));
        assert!(!settles(Base, false, false));
        assert!(settles(Base, false, true));
    }

    // Real output of `git push --porcelain` to upstream-gateway r26.08.28 (load suite stack, git 2.50),
    // trailing sideband padding included. Our status line, identical in every failure:
    const OUT_REJECTED: &str = "To http://upstream:8000/private/depot.git@86d78ece6300aa11713fad52a25c3d67d71d7c55:/.git\n!\t06fa8db73ba27584c06578336216caa9d0ad7e4f:refs/heads/main\t[remote rejected] (hook declined)\nDone\n";
    const OUT_OK: &str = "To http://upstream:8000/private/depot.git@59939870d77794360107b25e441ceb2734bd60ea:/.git\n*\t224c8f027fd3def9fbc98cabe873fb1dde50733f:refs/heads/main\t[new branch]\nDone\n";
    const ERR_OK: &str = "remote: upstream-gateway: pre-receive hook        \nremote: upstream: response status: 200 OK        \nremote: upstream: response body:        \nremote: \nremote: To http://upstream-relay:8080/private/depot.git        \nremote:    5993987..224c8f0  PUSH_PUSH -> main        \n";
    /// The upstream moved since H: its own status line, relayed by upstream.
    const ERR_CONFLICT: &str = "remote: upstream-gateway: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: To http://upstream-relay:8080/private/depot.git        \nremote:  ! [rejected]        PUSH_PUSH -> main (non-fast-forward)        \nremote: error: failed to push some refs to 'http://upstream-relay:8080/private/depot.git'        \nremote: hint: Updates were rejected because a pushed branch tip is behind its remote        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://upstream:8000/private/depot.git@224c8f027fd3def9fbc98cabe873fb1dde50733f:/.git'\n";
    /// An upstream hook refused, its message carrying a conflict keyword (`remote: remote:`).
    const ERR_HOOK: &str = "remote: upstream-gateway: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: remote: protected branch: cannot lock ref refs/heads/main                \nremote: To http://upstream-relay:8080/private/depot.git        \nremote:  ! [remote rejected] PUSH_PUSH -> main (pre-receive hook declined)        \nremote: error: failed to push some refs to 'http://upstream-relay:8080/private/depot.git'        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://upstream:8000/private/depot.git@86d78ece6300aa11713fad52a25c3d67d71d7c55:/.git'\n";
    /// F1: the upstream applied the write, its answer was lost on the way back to upstream.
    const ERR_DROPPED: &str = "remote: upstream-gateway: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: error: RPC failed; curl 52 Empty reply from server        \nremote: send-pack: unexpected disconnect while reading sideband packet        \nremote: fatal: the remote end hung up unexpectedly        \nremote: Everything up-to-date        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://upstream:8000/private/depot.git@86d78ece6300aa11713fad52a25c3d67d71d7c55:/.git'\n";
    /// upstream failing on a step of its own after the write, with a conflict keyword.
    const ERR_PUSH_LOCK: &str = "remote: upstream-gateway: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: error: cannot lock ref 'refs/upstream/upstream/main': is at 1 but expected 2        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs\n";

    /// Service token refused by the upstream on the write (HTTP 403 relayed by upstream, measured
    /// on the load suite stack), plus a free-form line as GitHub sends it.
    const ERR_TOKEN: &str = "remote: upstream-gateway: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: remote: Permission to acme/SECRET-NAME.git denied to bot.        \nremote: fatal: unable to access 'http://upstream-relay:8080/private/depot.git/': The requested URL returned error: 403        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://upstream:8000/private/depot.git@588b6ec653374c1c7ed1080df17f5b096127d45a:/.git'\n";

    /// #83: a service token refused without a status line is not a refusal: "unknown", with a
    /// fixed alert and the token evicted, no upstream text in any log line.
    #[tokio::test]
    async fn refused_token_is_unknown_with_alert_and_eviction() {
        let (buf, _g) = capture_logs();
        reset_logs(&buf);
        let write = WriteCall::new(false, false, OUT_REJECTED, ERR_TOKEN, "main");
        assert!(write.refusal.is_none());
        let (c, n, _) = concluded(
            write,
            vec![Some(BASE); 50],
            None,
            Duration::from_millis(1500),
        )
        .await;
        assert_eq!(c.outcome, PushOutcome::Unknown);
        assert!(n >= 3, "{n} reads");
        let write = WriteCall::new(false, false, OUT_REJECTED, ERR_TOKEN, "main");
        let evicted = std::sync::atomic::AtomicUsize::new(0);
        let did = evict_refused_token(&write, c.outcome, "t1", "acme/repo", || async {
            evicted.fetch_add(1, Ordering::SeqCst);
        })
        .await;
        assert!(did);
        assert_eq!(evicted.load(Ordering::SeqCst), 1);
        let l = logs(&buf);
        assert!(
            l.contains("ALERT upstream configuration: service token cannot write"),
            "{l}"
        );
        assert!(l.contains("ALERT: push outcome unknown"), "{l}");
        for leak in [
            "SECRET-NAME",
            "Permission to",
            "unable to access",
            "returned error",
        ] {
            assert!(!l.contains(leak), "{leak} in {l}");
        }
        // The client only gets the fixed "unknown" line (`unknown_outcome_is_not_a_refusal`).
        // An accepted push or another failure never evicts the token.
        let none = || async { panic!("evicted") };
        assert!(!evict_refused_token(&write, PushOutcome::Accepted, "t1", "r", none).await);
        let other = WriteCall::new(false, false, OUT_REJECTED, ERR_DROPPED, "main");
        assert!(!evict_refused_token(&other, PushOutcome::Unknown, "t1", "r", none).await);
    }

    /// #83 point 1: only the upstream's own status line for the branch is an explicit answer;
    /// a keyword anywhere else never is.
    #[test]
    fn upstream_refusal_needs_both_status_lines() {
        let r = |out: &str, err: &str| upstream_refusal(out, err, "main");
        assert_eq!(
            r(OUT_REJECTED, ERR_CONFLICT).as_deref(),
            Some("non-fast-forward")
        );
        assert_eq!(
            r(OUT_REJECTED, ERR_HOOK).as_deref(),
            Some("pre-receive hook declined")
        );
        // Keywords ("hook declined", "cannot lock ref") outside the upstream's status line.
        assert_eq!(r(OUT_REJECTED, ERR_DROPPED), None);
        assert_eq!(r(OUT_REJECTED, ERR_PUSH_LOCK), None);
        // upstream refusing our credentials: no ref status at all.
        assert_eq!(
            r(
                "",
                "fatal: Authentication failed for 'http://upstream:8000/x.git/'\n"
            ),
            None
        );
        // Our status line missing or not a rejection, another branch, or a line the upstream
        // itself sent (double prefix).
        assert_eq!(r("", ERR_CONFLICT), None);
        assert_eq!(r(OUT_OK, ERR_CONFLICT), None);
        assert_eq!(
            r(
                OUT_REJECTED,
                "remote:  ! [rejected]        PUSH_PUSH -> dev (fetch first)\n"
            ),
            None
        );
        assert_eq!(
            r(
                OUT_REJECTED,
                "remote: remote:  ! [rejected] x -> main (fetch first)\n"
            ),
            None
        );
        assert_eq!(upstream_refusal(OUT_REJECTED, ERR_CONFLICT, "dev"), None);
        // Write reported ok: never an answer.
        assert!(WriteCall::new(false, true, OUT_OK, ERR_OK, "main")
            .refusal
            .is_none());
        // Cause classified from the status line only.
        let cause = |err: &str| classify_upstream_failure(&r(OUT_REJECTED, err).unwrap(), false);
        assert_eq!(cause(ERR_CONFLICT), UpstreamFailure::Conflict);
        assert_eq!(cause(ERR_HOOK), UpstreamFailure::Rejected);
    }

    #[test]
    fn direct_upstream_refusal_uses_only_porcelain_for_the_branch() {
        let rejected = "To https://github.example/org/repo.git\n\
!\tHEAD:refs/heads/main\t[remote rejected] (pre-receive hook declined)\n\
Done\n";
        let write = WriteCall::new(true, false, rejected, "", "main");
        assert_eq!(write.refusal.as_deref(), Some("pre-receive hook declined"));
        assert!(!write.lease_conflict);

        let stale = "!\tHEAD:refs/heads/main\t[rejected] (stale info)\n";
        let write = WriteCall::new(true, false, stale, "", "main");
        assert_eq!(write.refusal.as_deref(), Some("stale info"));
        assert!(write.lease_conflict);

        for stderr in [
            "remote: HTTP 401 Unauthorized\n",
            "remote: HTTP 403 Forbidden\n",
            "fatal: cannot lock ref 'refs/heads/main'\n",
        ] {
            let write = WriteCall::new(true, false, "", stderr, "main");
            assert!(write.refusal.is_none(), "unexpected refusal for {stderr:?}");
        }
    }

    #[test]
    fn fast_forward_refusals_use_git_fetch_first_reason() {
        assert_eq!(
            refusal_status(&[Refusal::new("refs/heads/main", Code::FastForward)]),
            Err(FETCH_FIRST_REASON)
        );
        assert_eq!(
            refusal_status(&[Refusal::new("refs/heads/main", Code::Unauthorized)]),
            Err(NG_REASON)
        );
        let ff = Finished::refused(&[Refusal::new("refs/heads/main", Code::FastForward)]);
        let ordinary = Finished::refused(&[Refusal::new("refs/heads/main", Code::Unauthorized)]);
        assert!(matches!(
            ff,
            Finished::Report {
                status: Err(FETCH_FIRST_REASON),
                ..
            }
        ));
        assert!(matches!(
            ordinary,
            Finished::Report {
                status: Err(NG_REASON),
                ..
            }
        ));
    }

    /// #91: upstream's receive-pack rejects a stale exact lease locally, so there is no upstream
    /// status line to relay. That status is still conclusive and must never become "unknown",
    /// including when the branch was rolled back below the commit on which rights were checked.
    #[tokio::test]
    async fn stale_lease_is_a_conclusive_upstream_conflict() {
        assert_eq!(
            force_with_lease("main", "0123456789012345678901234567890123456789"),
            "--force-with-lease=refs/heads/main:0123456789012345678901234567890123456789"
        );
        let out = "To http://upstream/private/depot.git\n\
!\tHEAD:refs/heads/main\t[rejected] (stale info)\nDone\n";
        assert!(lease_refusal(out, "main"));
        assert!(lease_refusal(
            "!\t0123456789012345678901234567890123456789:refs/heads/main\t[rejected] (stale info)\n",
            "main"
        ));
        assert!(lease_refusal(
            "!\trefs/heads/main\t[rejected] (stale info)\n",
            "main"
        ));
        assert!(!lease_refusal(
            "!\tHEAD:refs/heads/dev\t[rejected] (stale info)\n",
            "main"
        ));
        let write = WriteCall::new(false, false, out, "", "main");
        assert_eq!(write.refusal.as_deref(), Some("stale info"));
        assert!(write.lease_conflict);

        // The read-back tip is an ancestor of H, so ancestry is deliberately unknown. The lease
        // itself proves that the replayed commit was never written.
        let (done, _, _) = concluded(
            write,
            vec![Some("ancestor"); 50],
            Some(Observed::Unknown),
            Duration::from_millis(250),
        )
        .await;
        assert_eq!(done.outcome, PushOutcome::Refused { head_moved: true });
        assert_eq!(done.failure, UpstreamFailure::Conflict);
        assert_eq!(done.failure.explanation(), acl::push_policy::MAIN_MOVED);
        assert!(!done.failure.explanation().contains("stale info"));
    }

    #[test]
    fn lease_accepts_the_checked_tip_and_rejects_a_concurrent_advance() {
        let accepted = WriteCall::new(false, true, OUT_OK, ERR_OK, "main");
        assert!(!accepted.lease_conflict);
        assert_eq!(
            decide_outcome(true, false, Observed::Tip),
            PushOutcome::Accepted
        );

        // The same CAS status is produced when main advances from H to Y. It is a refusal before
        // the replayed commit can be written, regardless of whether Y is ahead or the branch was
        // rolled back below H.
        let advanced = WriteCall::new(
            false,
            false,
            "!\tHEAD:refs/heads/main\t[rejected] (stale info)\n",
            "",
            "main",
        );
        assert!(advanced.lease_conflict);
        assert_eq!(advanced.refusal.as_deref(), Some("stale info"));
    }

    #[tokio::test]
    async fn stale_lease_keeps_positive_read_back() {
        let out = "To http://upstream/private/depot.git\n\
!\tHEAD:refs/heads/main\t[rejected] (stale info)\nDone\n";
        let (done_tip, _, _) = concluded(
            WriteCall::new(false, false, out, "", "main"),
            vec![Some(TIP)],
            None,
            Duration::from_millis(250),
        )
        .await;
        assert_eq!(done_tip.outcome, PushOutcome::Accepted);
        assert_eq!(done_tip.seen, Observed::Tip);

        let (done_desc, _, _) = concluded(
            WriteCall::new(false, false, out, "", "main"),
            vec![Some("newer")],
            Some(Observed::Descendant),
            Duration::from_millis(250),
        )
        .await;
        assert_eq!(done_desc.outcome, PushOutcome::Accepted);
        assert_eq!(done_desc.seen, Observed::Descendant);
    }

    /// Scripted read-back: `reads` are returned in order (`None` = read error), then errors;
    /// `relation` answers every ancestry check (`None` = never answers).
    type Fut<T> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T>> + Send>>;
    type Calls = std::sync::Arc<std::sync::atomic::AtomicUsize>;

    fn script(
        reads: Vec<Option<&'static str>>,
        relation: Option<Observed>,
    ) -> (
        Calls,
        impl FnMut() -> Fut<String>,
        impl FnMut(String) -> Fut<Observed>,
    ) {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reads = std::sync::Arc::new(reads);
        let (c, r) = (calls.clone(), reads.clone());
        let read = move || {
            let i = c.fetch_add(1, Ordering::SeqCst);
            let next = r.get(i).copied().flatten();
            Box::pin(async move { next.map(str::to_string).context("upstream unreachable") })
                as Fut<String>
        };
        let relate = move |_g: String| {
            Box::pin(async move {
                match relation {
                    Some(o) => Ok(o),
                    None => {
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                        Ok(Observed::Unknown)
                    }
                }
            }) as Fut<Observed>
        };
        (calls, read, relate)
    }

    async fn scripted(
        reads: Vec<Option<&'static str>>,
        relation: Option<Observed>,
        write_ok: bool,
        answered: bool,
        budget: Duration,
    ) -> ((Observed, Option<String>), usize, Duration) {
        let (calls, read, relate) = script(reads, relation);
        let t = std::time::Instant::now();
        let out = read_back_loop(read, relate, BASE, TIP, write_ok, answered, "t1", budget).await;
        (out, calls.load(Ordering::SeqCst), t.elapsed())
    }

    /// The whole decision from the write call's real output: [`WriteCall::new`] then
    /// [`conclude`] over scripted reads.
    async fn concluded(
        write: WriteCall,
        reads: Vec<Option<&'static str>>,
        relation: Option<Observed>,
        budget: Duration,
    ) -> (Concluded, usize, Duration) {
        let (calls, read, relate) = script(reads, relation);
        let t = std::time::Instant::now();
        let out = conclude(&write, read, relate, BASE, TIP, "t1", budget).await;
        (out, calls.load(Ordering::SeqCst), t.elapsed())
    }

    /// Log lines written while the returned guard lives (current thread).
    fn capture_logs() -> (
        std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        crate::telemetry::CaptureGuard,
    ) {
        #[derive(Clone)]
        struct Buf(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let w = Buf(buf.clone());
        let sub = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || w.clone())
            .finish();
        // Same helper as the telemetry tests: lines reached first on other test threads are not
        // lost.
        (buf, crate::telemetry::capture_logs(sub))
    }

    /// Clears the captured lines.
    fn reset_logs(buf: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>) {
        buf.lock().unwrap().clear();
    }

    fn logs(buf: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>) -> String {
        String::from_utf8_lossy(&buf.lock().unwrap()).into_owned()
    }

    /// #83 point 1 (c), from the write call's real output to the outcome.
    #[tokio::test]
    async fn outcome_from_write_output() {
        let budget = Duration::from_millis(2500);
        let failed = |err: &str| WriteCall::new(false, false, OUT_REJECTED, err, "main");
        // (i) Keyword outside the upstream's status line, tip stays H: unknown, never refused.
        for err in [ERR_PUSH_LOCK, ERR_DROPPED] {
            let (c, n, _) = concluded(failed(err), vec![Some(BASE); 50], None, budget).await;
            assert_eq!(c.outcome, PushOutcome::Unknown, "{err}");
            assert!(n >= 3, "{n} reads");
        }
        // (ii) The upstream's status line, H read twice, spaced: refused with its cause.
        let (c, n, t) = concluded(failed(ERR_CONFLICT), vec![Some(BASE); 50], None, budget).await;
        assert_eq!(c.outcome, PushOutcome::Refused { head_moved: false });
        assert_eq!((c.failure, n), (UpstreamFailure::Conflict, 2));
        assert!(t >= REFUSAL_READ_GAP, "{t:?}");
        let (c, _, _) = concluded(failed(ERR_HOOK), vec![Some(BASE); 50], None, budget).await;
        assert_eq!(c.outcome, PushOutcome::Refused { head_moved: false });
        assert_eq!(c.failure, UpstreamFailure::Rejected);
        // A single read of H (upstream gone right after): never a refusal.
        let (c, _, _) = concluded(failed(ERR_CONFLICT), vec![Some(BASE)], None, budget).await;
        assert_eq!(c.outcome, PushOutcome::Unknown);
        // (iii) The upstream's status line, then H, then C on the second read: accepted.
        let (c, n, _) = concluded(
            failed(ERR_CONFLICT),
            vec![Some(BASE), Some(TIP)],
            None,
            budget,
        )
        .await;
        assert_eq!((c.outcome, n), (PushOutcome::Accepted, 2));
    }

    /// #83 point 3: chains through the read-back loop, alerts checked.
    #[tokio::test]
    async fn outcome_chains_and_alerts() {
        let budget = Duration::from_millis(1500);
        let (buf, _g) = capture_logs();
        reset_logs(&buf);
        // Write failed (answer lost), main moved without C: refused, "main changed".
        let write = WriteCall::new(false, false, OUT_REJECTED, ERR_DROPPED, "main");
        let (c, n, _) = concluded(write, vec![Some(OTHER)], Some(Observed::Moved), budget).await;
        assert_eq!(c.outcome, PushOutcome::Refused { head_moved: true });
        assert_eq!((c.failure, n), (UpstreamFailure::Conflict, 1));
        assert!(!logs(&buf).contains("ALERT"));
        // Write reported ok, H for the whole budget: unknown, with an alert.
        let ok = || WriteCall::new(false, true, OUT_OK, ERR_OK, "main");
        reset_logs(&buf);
        let (c, n, t) = concluded(ok(), vec![Some(BASE); 50], None, budget).await;
        assert_eq!((c.outcome, c.seen), (PushOutcome::Unknown, Observed::Base));
        assert!(n >= 3 && t <= budget + Duration::from_millis(400));
        let l = logs(&buf);
        assert!(
            l.contains("ALERT: push outcome unknown")
                && l.contains("error_kind=\"push_outcome_unknown\""),
            "{l}"
        );
        assert!(l.contains("write_ok=true"), "{l}");
        // Write reported ok, main moved without C: unknown, with an alert.
        reset_logs(&buf);
        let (c, _, _) = concluded(ok(), vec![Some(OTHER)], Some(Observed::Moved), budget).await;
        assert_eq!((c.outcome, c.seen), (PushOutcome::Unknown, Observed::Moved));
        assert!(logs(&buf).contains("ALERT: push outcome unknown"));
        // Read-back warnings carry only fixed error categories and no free-form text.
        reset_logs(&buf);
        let _ = concluded(ok(), vec![], None, Duration::from_millis(300)).await;
        let l = logs(&buf);
        assert!(
            l.contains("WARN") && l.contains("tip unreadable after write"),
            "{l}"
        );
        let warns: Vec<&str> = l.lines().filter(|x| x.contains(" WARN ")).collect();
        assert!(
            !warns.is_empty()
                && warns
                    .iter()
                    .all(|x| x.contains("error_kind=\"tip_unreadable\"")),
            "{l}"
        );
    }

    #[tokio::test]
    async fn read_back_loop_sequences() {
        let budget = Duration::from_millis(1500);
        let slack = Duration::from_millis(400);
        // B: H read once, then upstream gone: unknown (not "refused"), last tip kept for logs.
        for (write_ok, answered) in [(true, false), (false, false), (false, true)] {
            let ((seen, last), n, _) =
                scripted(vec![Some(BASE)], None, write_ok, answered, budget).await;
            assert_eq!((seen, last.as_deref()), (Observed::Unknown, Some(BASE)));
            assert!(n >= 2);
            assert_eq!(
                decide_outcome(write_ok, answered, seen),
                PushOutcome::Unknown,
                "a stale H must not become a refusal"
            );
        }
        // A: write call failed without answer (timeout, connection cut), G stays on H for the
        // whole budget: unknown, after several reads.
        let reads = vec![Some(BASE); 50];
        let ((seen, _), n, t) = scripted(reads, None, false, false, budget).await;
        assert_eq!(seen, Observed::Base);
        assert!(n >= 3, "{n} reads");
        assert!(t <= budget + slack);
        assert_eq!(decide_outcome(false, false, seen), PushOutcome::Unknown);
        // Same with an explicit upstream answer: two reads of H, spaced, then refused.
        let ((seen, _), n, t) = scripted(vec![Some(BASE); 50], None, false, true, budget).await;
        assert_eq!((seen, n), (Observed::Base, REFUSAL_READS as usize));
        assert!(t >= REFUSAL_READ_GAP);
        // H, then an error, then H: not two reads in a row.
        let reads = vec![Some(BASE), None, Some(BASE)];
        let ((seen, _), _, _) = scripted(reads, None, false, true, budget).await;
        assert_eq!(seen, Observed::Unknown);
        // The write lands late: H, H, then C.
        let reads = vec![Some(BASE), Some(BASE), Some(TIP)];
        let ((seen, _), n, _) = scripted(reads, None, false, false, budget).await;
        assert_eq!((seen, n), (Observed::Tip, 3));
        // A newer tip below which C is: accepted on the first read.
        let reads = vec![Some(OTHER)];
        let ((seen, _), n, _) =
            scripted(reads, Some(Observed::Descendant), true, false, budget).await;
        assert_eq!((seen, n), (Observed::Descendant, 1));
        // D: G older than H (relation unknown): retried, then unknown.
        let reads = vec![Some(OTHER); 50];
        let ((seen, _), n, _) =
            scripted(reads, Some(Observed::Unknown), false, false, budget).await;
        assert_eq!(seen, Observed::Unknown);
        assert!(n >= 2);
        // C: an ancestry check that never answers stays within the budget.
        let ((seen, _), _, t) = scripted(vec![Some(OTHER); 50], None, false, false, budget).await;
        assert_eq!(seen, Observed::Unknown);
        assert!(t <= budget + slack, "{t:?}");
    }

    /// The ancestry check relates G to C and H through a real smart-HTTP server
    /// (`git http-backend`), only with proofs, fetching nothing below H.

    #[test]
    fn command_branch_matches_single_head_ref_rules() {
        for branch in ["main", "feature/topic", "x.y", "x-y", "x_1", "feat/élan+2"] {
            assert_eq!(
                command_branch(&format!("refs/heads/{branch}")),
                Some(branch)
            );
        }
        for name in [
            "refs/tags/v1",
            "refs/heads/",
            "refs/heads/../x",
            "refs/heads/x..y",
            "refs/heads/x@{y}",
            "refs/heads/x.lock",
            "refs/heads/-lead",
            "refs/heads/@",
            "refs/heads/HEAD",
            "refs/heads/end.",
            "refs/heads/feat/.private",
            "refs/heads/feat//x",
            "refs/heads/has space",
            "refs/heads/control\nchar",
        ] {
            assert!(
                command_branch(name).is_none(),
                "accepted invalid ref {name:?}"
            );
        }
        let long = format!("refs/heads/{}", "a".repeat(MAX_BRANCH_NAME_BYTES + 1));
        assert!(command_branch(&long).is_none());
    }

    /// Imports a view from a facets repository under `facets_root`, laid out as in production
    /// (its blobs are in the sibling `main.git`, a relative alternate), then checks that the push
    /// repository holds the objects itself.
    async fn import_view_from(facets_root: &Path, state: &Path, read_only: bool) {
        use std::os::unix::fs::PermissionsExt;
        let main = facets_root.join("main.git");
        let facets = facets_root.join("facets.git");
        for dir in [&main, &facets] {
            std::fs::create_dir_all(dir).unwrap();
            gitcmd::run(
                gitcmd::git_command(dir, None).args(["init", "--bare", "--quiet"]),
                Input::None,
            )
            .await
            .unwrap();
        }
        std::fs::write(
            facets.join("objects/info/alternates"),
            "../../main.git/objects\n",
        )
        .unwrap();
        let git = |dir: PathBuf, args: Vec<String>, input: String| async move {
            let out = gitcmd::run(
                gitcmd::git_command(&dir, None).args(args),
                Input::Bytes(input.as_bytes()),
            )
            .await
            .unwrap();
            String::from_utf8(out).unwrap().trim().to_string()
        };
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let blob = git(
            main.clone(),
            args(&["hash-object", "-w", "--stdin"]),
            "hello\n".into(),
        )
        .await;
        let tree = git(
            facets.clone(),
            args(&["mktree"]),
            format!("100644 blob {blob}\tf\n"),
        )
        .await;
        let tip = git(
            facets.clone(),
            args(&["hash-object", "-t", "commit", "-w", "--stdin"]),
            format!("tree {tree}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n"),
        )
        .await;
        let pack_dir = facets.join("objects/pack");
        let mode = |m| std::fs::set_permissions(&pack_dir, PermissionsExt::from_mode(m)).unwrap();
        if read_only {
            mode(0o500);
        }

        let work = Work::new(state, None).await.unwrap();
        let tips = std::collections::BTreeSet::from([tip.as_str()]);
        let imported = work.import_facet_commits(&facets, &tips).await;
        if read_only {
            mode(0o700);
        }
        imported.unwrap();
        assert!(!work.dir.join("objects/info/alternates").exists());
        assert!(work.all_present(&[&tip, &tree, &blob]).await.unwrap());
    }

    /// The import writes nothing in the facets repository: its temporary files are created next
    /// to their destination, so that the final rename never crosses a volume boundary.
    #[tokio::test]
    async fn view_import_writes_only_in_the_push_repository() {
        let root = std::env::temp_dir().join(format!("git-acl-import-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        import_view_from(&root.join("cache"), &root.join("state"), true).await;
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Production layout: the cache is a mounted volume, the push state is not. Uses `/dev/shm`
    /// on Linux, or the directory named by `GITACL_TEST_OTHER_VOLUME`.
    #[tokio::test]
    async fn view_import_crosses_volumes() {
        use std::os::unix::fs::MetadataExt;
        let other = std::env::var_os("GITACL_TEST_OTHER_VOLUME")
            .map_or_else(|| PathBuf::from("/dev/shm"), PathBuf::from);
        let device = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        let temp = std::env::temp_dir();
        if device(&other).is_none() || device(&other) == device(&temp) {
            eprintln!("skipped: no second volume");
            return;
        }
        let name = format!("git-acl-import-volume-{}", std::process::id());
        let (cache, state) = (other.join(&name), temp.join(&name));
        for dir in [&cache, &state] {
            let _ = std::fs::remove_dir_all(dir);
        }
        import_view_from(&cache, &state, false).await;
        for dir in [&cache, &state] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn failed_step_names_the_step_only() {
        let failure: Result<()> = Err(anyhow::anyhow!("/private/path: upstream said no"));
        let e = failure.context(PushStep("import_view")).unwrap_err();
        assert_eq!(failed_step(&e), "import_view");
        assert_eq!(failed_step(&anyhow::anyhow!("/private/path")), "other");
    }

    #[tokio::test]
    async fn relate_direct_rewrite_preserves_unknown_for_deep_descendants() {
        let state = std::env::temp_dir().join(format!("git-acl-rewrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let work = Work::new(&state, None).await.unwrap();
        let tree = String::from_utf8(work.run_bytes(&["mktree"], b"").await.unwrap())
            .unwrap()
            .trim()
            .to_string();
        let commit = |parent: Option<&str>, message: &str| {
            let mut body = format!("tree {tree}\n");
            if let Some(parent) = parent {
                body.push_str(&format!("parent {parent}\n"));
            }
            body.push_str(&format!(
                "author A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\n{message}\n"
            ));
            let work = &work;
            async move {
                String::from_utf8(
                    work.run_bytes(
                        &["hash-object", "-t", "commit", "-w", "--stdin"],
                        body.as_bytes(),
                    )
                    .await
                    .unwrap(),
                )
                .unwrap()
                .trim()
                .to_string()
            }
        };
        let base = commit(None, "base").await;
        let tip = commit(Some(&base), "tip").await;
        let descendant = commit(Some(&tip), "descendant").await;
        let moved = commit(Some(&base), "moved").await;
        assert_eq!(
            work.relate_direct_rewrite(&tip, &base, &tip).await.unwrap(),
            Observed::Tip
        );
        assert_eq!(
            work.relate_direct_rewrite(&descendant, &base, &tip)
                .await
                .unwrap(),
            Observed::Descendant
        );
        assert_eq!(
            work.relate_direct_rewrite(&base, &base, &tip)
                .await
                .unwrap(),
            Observed::Base
        );
        assert_eq!(
            work.relate_direct_rewrite(&moved, &base, &tip)
                .await
                .unwrap(),
            Observed::Moved
        );
        let mut deep = tip.clone();
        for i in 0..=ANCESTRY_MAX_COMMITS {
            deep = commit(Some(&deep), &format!("deep-{i}")).await;
        }
        assert_eq!(
            work.relate_direct_rewrite(&deep, &base, &tip)
                .await
                .unwrap(),
            Observed::Unknown
        );
        drop(work);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[tokio::test]
    async fn ancestry_byte_cap_returns_unknown() {
        let state = std::env::temp_dir().join(format!("git-acl-byte-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let work = Work::new(&state, None).await.unwrap();
        let empty_tree = String::from_utf8(work.run_bytes(&["mktree"], b"").await.unwrap())
            .unwrap()
            .trim()
            .to_owned();
        let commit = |tree: String, parent: Option<String>, msg: String| {
            let work = &work;
            async move {
                let mut raw = format!("tree {tree}\n");
                if let Some(parent) = parent {
                    raw.push_str(&format!("parent {parent}\n"));
                }
                raw.push_str("author test <test@example.invalid> 1 +0000\ncommitter test <test@example.invalid> 1 +0000\n\n");
                raw.push_str(&msg);
                raw.push('\n');
                String::from_utf8(
                    work.run_bytes(
                        &["hash-object", "-t", "commit", "-w", "--stdin"],
                        raw.as_bytes(),
                    )
                    .await
                    .unwrap(),
                )
                .unwrap()
                .trim()
                .to_owned()
            }
        };
        let base = commit(empty_tree.clone(), None, "base".into()).await;
        let mut bytes = vec![0u8; (ANCESTRY_MAX_BYTES + 1024) as usize];
        let mut x = 0x9e3779b97f4a7c15u64;
        for byte in &mut bytes {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *byte = x as u8;
        }
        let blob = String::from_utf8(
            work.run_bytes(&["hash-object", "-w", "--stdin"], &bytes)
                .await
                .unwrap(),
        )
        .unwrap()
        .trim()
        .to_owned();
        let tree_line = format!("100644 blob {blob}\tlarge\n");
        let tree = String::from_utf8(
            work.run_bytes(&["mktree"], tree_line.as_bytes())
                .await
                .unwrap(),
        )
        .unwrap()
        .trim()
        .to_owned();
        let tip = commit(tree, Some(base.clone()), "large".into()).await;
        assert!(!work.is_bounded_descendant(&base, &tip).await.unwrap());
        assert!(work.range_bytes(&base, &tip).await.unwrap() > ANCESTRY_MAX_BYTES);
        drop(work);
        let _ = std::fs::remove_dir_all(&state);
    }

    /// Every file path under `dir`.
    #[cfg(any())]
    fn walk(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    out.extend(walk(&p));
                } else {
                    out.push(p.to_string_lossy().into_owned());
                }
            }
        }
        out
    }

    /// Minimal smart-HTTP git server for tests: each request runs `git http-backend` (CGI)
    /// over `root`.
    #[cfg(any())]
    async fn serve_git(root: PathBuf) -> u16 {
        use tokio::io::AsyncReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = l.accept().await else {
                    return;
                };
                let root = root.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = vec![0u8; 65536];
                    let head_end = loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let mut lines = head.lines();
                    let mut first = lines.next().unwrap_or("").split_whitespace();
                    let method = first.next().unwrap_or("GET").to_string();
                    let target = first.next().unwrap_or("/").to_string();
                    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                    let mut headers = HashMap::new();
                    for l in lines {
                        if let Some((k, v)) = l.split_once(':') {
                            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
                        }
                    }
                    let len: usize = headers
                        .get("content-length")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    let mut body = buf[head_end..].to_vec();
                    while body.len() < len {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&chunk[..n]);
                    }
                    let h = |k: &str| headers.get(k).cloned().unwrap_or_default();
                    let mut cmd = Command::new("git");
                    cmd.arg("http-backend")
                        .env("GIT_PROJECT_ROOT", &root)
                        .env("GIT_HTTP_EXPORT_ALL", "1")
                        .env("REQUEST_METHOD", &method)
                        .env("PATH_INFO", path)
                        .env("QUERY_STRING", query)
                        .env("CONTENT_TYPE", h("content-type"))
                        .env("CONTENT_LENGTH", body.len().to_string())
                        .env("HTTP_CONTENT_ENCODING", h("content-encoding"))
                        .env("GIT_PROTOCOL", h("git-protocol"))
                        .stdin(std::process::Stdio::piped())
                        .stdout(std::process::Stdio::piped());
                    let mut child = cmd.spawn().unwrap();
                    let mut stdin = child.stdin.take().unwrap();
                    stdin.write_all(&body).await.unwrap();
                    drop(stdin);
                    let out = child.wait_with_output().await.unwrap().stdout;
                    let split = out
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|i| (i, 4))
                        .or_else(|| out.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2)))
                        .unwrap_or((0, 0));
                    let cgi_head = String::from_utf8_lossy(&out[..split.0]).to_string();
                    let cgi_body = &out[split.0 + split.1..];
                    let mut status = "200 OK".to_string();
                    let mut resp = String::new();
                    for l in cgi_head.lines() {
                        match l.split_once(':') {
                            Some((k, v)) if k.eq_ignore_ascii_case("status") => {
                                status = v.trim().to_string()
                            }
                            Some(_) => resp.push_str(&format!("{l}\r\n")),
                            None => {}
                        }
                    }
                    let mut r = format!(
                        "HTTP/1.0 {status}\r\n{resp}Content-Length: {}\r\n\r\n",
                        cgi_body.len()
                    )
                    .into_bytes();
                    r.extend_from_slice(cgi_body);
                    let _ = sock.write_all(&r).await;
                });
            }
        });
        port
    }

    /// Fixed client lines (SEC-25): no upstream text, never worded as a refusal.
    #[test]
    fn unknown_outcome_is_not_a_refusal() {
        assert!(OUTCOME_UNKNOWN.starts_with("git-acl: push outcome unknown"));
        for m in [OUTCOME_UNKNOWN, UNKNOWN_REASON, VIEW_DIFFERS] {
            assert!(!m.contains("denied"), "{m}");
        }
        let o = Outcome {
            sideband: true,
            report: true,
            refs: vec!["refs/heads/main".into()],
        };
        let resp = o.reply(&[OUTCOME_UNKNOWN.to_string()], Err(UNKNOWN_REASON));
        assert_eq!(resp.status(), StatusCode::OK);
        let accepted = o.reply(&[VIEW_DIFFERS.to_string()], Ok(()));
        assert_eq!(accepted.status(), StatusCode::OK);
    }

    #[test]
    fn view_differs_warning_directs_callers_to_sync() {
        assert_eq!(
            VIEW_DIFFERS,
            "git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run gfct sync before your next push"
        );
    }

    #[test]
    fn upstream_body_is_not_logged() {
        let err = "git push --quiet failed: remote: upstream-gateway: pre-receive hook\n\
                   remote: upstream: response status: 500 Internal Server Error\n\
                   remote: upstream: response body:\nremote: remote: denied: SECRET-X\n";
        let s = upstream_summary(err);
        assert_eq!(s, "upstream status 500 Internal Server Error");
        assert!(!upstream_summary("remote: SECRET-X").contains("SECRET"));
    }

    #[test]
    fn git_url_encodes_filter_characters() {
        assert_eq!(
            git_url("http://j/r.git@abc:~(history=\"no-splice\")[:rev(<abc:/,_:/)].git"),
            "http://j/r.git@abc:~(history=%22no-splice%22)[:rev(%3Cabc:/,_:/)].git"
        );
        assert_eq!(
            git_url("http://j/r.git@abc:/:exclude[::a b].git"),
            "http://j/r.git@abc:/:exclude[::a%20b].git"
        );
    }

    #[test]
    fn commit_rewrite_keeps_headers_and_message() {
        let raw = b"tree aaaa\nparent bbbb\nauthor A <a@x> 1 +0000\ncommitter C <c@x> 2 +0100\n\nmessage\n\nbody\n";
        let (out, rewritten) = rewrite_commit(raw, "tttt", "pppp", None).unwrap();
        assert!(!rewritten);
        assert_eq!(
            out,
            b"tree tttt\nparent pppp\nauthor A <a@x> 1 +0000\ncommitter C <c@x> 2 +0100\n\nmessage\n\nbody\n"
        );
        let root = b"tree aaaa\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n";
        assert_eq!(
            rewrite_commit(root, "t", "p", None).unwrap().0,
            b"tree t\nparent p\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n"
        );
        assert!(rewrite_commit(b"tree a", "t", "p", None).is_err());
    }

    #[test]
    fn commit_rewrite_replaces_the_author_and_committer_but_not_their_dates() {
        let raw = b"tree aaaa\nparent bbbb\nauthor Eve <eve@x> 1 -0930\ncommitter A <a@x> 2 +0100\ngpgsig x\n y\nencoding ISO-8859-1\n\nauthor Eve <eve@x> 3 +0000\n";
        let expected = b"tree t\nparent p\nauthor A <a@x> 1 -0930\ncommitter A <a@x> 2 +0100\nencoding ISO-8859-1\n\nauthor Eve <eve@x> 3 +0000\n";
        let (out, rewritten) = rewrite_commit(raw, "t", "p", Some("A <a@x>")).unwrap();
        assert!(rewritten);
        assert_eq!(out, expected);
        // Already canonical: same bytes, nothing reported.
        let (again, rewritten) = rewrite_commit(&out, "t", "p", Some("A <a@x>")).unwrap();
        assert!(!rewritten);
        assert_eq!(again, expected);
        let undated = b"tree a\nauthor A <a@x>\ncommitter A <a@x> 1 +0000\n\nm\n";
        assert!(rewrite_commit(undated, "t", "p", Some("A <a@x>")).is_err());
    }

    #[test]
    fn path_set_detects_file_directory_collisions() {
        let mut t = PathSet::default();
        t.insert("rh/direction/grille.md");
        t.insert("dev/notes.md");
        assert!(t.conflicts("rh/direction"));
        assert!(t.conflicts("rh"));
        assert!(t.conflicts("dev/notes.md/x"));
        assert!(!t.conflicts("dev/notes.md"));
        assert!(!t.conflicts("rh/direction/other.md"));
        t.remove("rh/direction/grille.md");
        assert!(!t.conflicts("rh/direction"));
        assert!(!t.conflicts("rh"));
    }

    #[test]
    fn raw_diff_parsing() {
        let out = b":000000 100644 0000000000000000000000000000000000000000 \
1111111111111111111111111111111111111111 A\0dev/a b.md\0\
:100644 000000 2222222222222222222222222222222222222222 \
0000000000000000000000000000000000000000 D\0rh/x.md\0\
:000000 160000 0000000000000000000000000000000000000000 \
3333333333333333333333333333333333333333 A\0dev/sm\0";
        let d = parse_raw_diff(out).unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].path, "dev/a b.md");
        assert_eq!((d[0].old_mode, d[0].new_mode), (0, 0o100644));
        assert_eq!(d[1].new_mode, 0);
        assert_eq!(d[2].new_mode, MODE_GITLINK);
        assert!(parse_raw_diff(b"garbage\0x\0").is_err());
        assert!(parse_raw_diff(
            b":000000 100644 0000000000000000000000000000000000000000 \
1111111111111111111111111111111111111111 A\0x/\xffsecret\0"
        )
        .is_err());
        assert!(parse_raw_diff(b"").unwrap().is_empty());
    }

    #[tokio::test]
    async fn upstream_links_reads_symlinks_and_skips_their_non_utf8_paths() {
        let state = std::env::temp_dir().join(format!("git-acl-links-{}", std::process::id()));
        let work = Work::new(&state, None).await.unwrap();
        let id = |b: Vec<u8>| String::from_utf8(b).unwrap().trim().to_string();
        let mut blobs = Vec::new();
        for text in ["version: 2\nsymlinks: intra-facet\n", "a.md"] {
            blobs.push(id(work
                .run_bytes(&["hash-object", "-w", "--stdin"], text.as_bytes())
                .await
                .unwrap()));
        }
        let (rules, target) = (&blobs[0], &blobs[1]);
        let submodule = "1".repeat(40);
        let mut index = format!(
            "100644 {rules}\t.permissions\0100644 {target}\tdev/a.md\0\
             120000 {target}\tdev/link\0160000 {submodule}\tdev/module\0"
        )
        .into_bytes();
        // Decoded lossily, the names of each pair would become the same key.
        for entry in [
            format!("120000 {target}"),
            format!("160000 {submodule}"),
            format!("100644 {target}"),
        ] {
            for name in [b"\xfe", b"\xff"] {
                index.extend_from_slice(format!("{entry}\tdev/{}-", &entry[..6]).as_bytes());
                index.extend_from_slice(name);
                index.push(0);
            }
        }
        work.run_index(&["update-index", "-z", "--add", "--index-info"], &index)
            .await
            .unwrap();
        let tree = id(work
            .run_index(&["write-tree", "--missing-ok"], b"")
            .await
            .unwrap());
        let listed = work
            .run_bytes(&["ls-tree", "-r", "-z", &tree], b"")
            .await
            .unwrap();
        assert_eq!(listed.iter().filter(|b| **b == 0).count(), 10);

        let links = work.upstream_links(&tree).await.unwrap();
        assert_eq!(links.policy, acl::SymlinkPolicy::IntraFacet);
        assert_eq!(
            links.nodes.into_iter().collect::<Vec<_>>(),
            [
                ("dev/link".to_string(), Node::Link(Some(b"a.md".to_vec()))),
                ("dev/module".to_string(), Node::Other),
            ]
        );
    }

    #[tokio::test]
    async fn replay_keeps_hidden_content_and_refuses_collisions() {
        let state = std::env::temp_dir().join(format!("git-acl-replay-{}", std::process::id()));
        let work = Work::new(&state, None).await.unwrap();
        let blob = |t: &'static str| {
            let w = &work;
            async move {
                let id = w
                    .run_bytes(&["hash-object", "-w", "--stdin"], t.as_bytes())
                    .await
                    .unwrap();
                String::from_utf8(id).unwrap().trim().to_string()
            }
        };
        let (secret, notes, new_notes, extra, weird_secret) = (
            blob("secret").await,
            blob("notes").await,
            blob("notes v2").await,
            blob("new").await,
            blob("non-utf8 secret").await,
        );
        // H: a hidden folder (rh/direction/), a visible file, and an old path with non-UTF-8
        // bytes. The latter must remain in the collision set without making an untouched push
        // fail.
        let mut index =
            format!("100644 {secret}\trh/direction/grille.md\0100644 {notes}\tdev/notes.md\0")
                .into_bytes();
        index.extend_from_slice(format!("100644 {weird_secret}\tx/").as_bytes());
        index.push(0xff);
        index.extend_from_slice(b"secret\0");
        work.run_index(&["update-index", "-z", "--add", "--index-info"], &index)
            .await
            .unwrap();
        let tree = String::from_utf8(work.run_index(&["write-tree"], b"").await.unwrap()).unwrap();
        let commit = |tree: &str, msg: &str| {
            format!(
                "tree {}\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\n{msg}\n",
                tree.trim()
            )
        };
        let id = |b: Vec<u8>| String::from_utf8(b).unwrap().trim().to_string();
        let head = id(work
            .run_bytes(
                &["hash-object", "-t", "commit", "-w", "--stdin"],
                commit(&tree, "H").as_bytes(),
            )
            .await
            .unwrap());
        // Pushed commit (view without rh/direction/): dev/notes.md modified, dev/a.md added.
        let pushed_c = id(work
            .run_bytes(
                &["hash-object", "-t", "commit", "-w", "--stdin"],
                commit(&tree, "push").as_bytes(),
            )
            .await
            .unwrap());
        let entry = |oid: &str| {
            Some(Entry {
                mode: 0o100644,
                oid: oid.to_string(),
                size: 1,
                text: None,
            })
        };
        let change = |path: &str, new: Option<Entry>| Change {
            path: path.into(),
            old: None,
            new,
        };
        let pushed = vec![PushCommit {
            id: pushed_c.clone(),
            changes: vec![
                change("dev/a.md", entry(&extra)),
                change("dev/notes.md", entry(&new_notes)),
            ],
        }];
        let Replayed {
            tip,
            view_tip,
            author_rewritten,
        } = work.replay_on(&head, &pushed, 0, "A <a@x>").await.unwrap();
        assert_eq!((view_tip, author_rewritten), (pushed_c.clone(), false));
        let parent = work.run(&["rev-parse", &format!("{tip}^")]).await.unwrap();
        assert_eq!(parent.trim(), head);
        let files = work
            .run_bytes(
                &[
                    "-c",
                    "core.quotePath=false",
                    "ls-tree",
                    "-r",
                    "--name-only",
                    &tip,
                ],
                b"",
            )
            .await
            .unwrap();
        assert!(files
            .windows(b"x/\xffsecret\n".len())
            .any(|w| w == b"x/\xffsecret\n"));
        let msg = work
            .run(&["log", "-1", "--format=%an|%s", &tip])
            .await
            .unwrap();
        assert_eq!(msg.trim(), "A|push");
        // A file replacing the hidden folder: replay fails, nothing is overwritten.
        let collide = vec![PushCommit {
            id: pushed_c.clone(),
            changes: vec![change("rh/direction", entry(&extra))],
        }];
        assert!(work.replay_on(&head, &collide, 0, "A <a@x>").await.is_err());
        let non_utf8_collision = vec![PushCommit {
            id: pushed_c.clone(),
            changes: vec![change("x", entry(&extra))],
        }];
        assert!(work
            .replay_on(&head, &non_utf8_collision, 0, "A <a@x>")
            .await
            .is_err());
        drop(work);
        let _ = std::fs::remove_dir_all(&state);
    }

    /// Temporary repo is created with mode 0700 and removed on drop.
    #[tokio::test]
    async fn work_dir_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        let state = std::env::temp_dir().join(format!("git-acl-test-{}", std::process::id()));
        let work = Work::new(&state, Some(Secret::new("Basic secret")))
            .await
            .unwrap();
        let dir = work.dir.clone();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(dir.join("HEAD").exists());
        drop(work);
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(&state);
    }

    #[tokio::test]
    async fn output_with_auth_none_does_not_reuse_loopback_auth() {
        let seen = Arc::new(std::sync::Mutex::new(None::<String>));
        let seen_request = seen.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = axum::Router::new().fallback(move |request: Request<Body>| {
            let seen = seen_request.clone();
            async move {
                *seen.lock().unwrap() = request
                    .headers()
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap()
            }
        });
        tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });

        let state =
            std::env::temp_dir().join(format!("git-acl-output-auth-{}", std::process::id()));
        let work = Work::new(&state, Some(Secret::new("Basic loopback-secret")))
            .await
            .unwrap();
        let url = format!("http://{address}/repo.git");
        let output = work
            .output_with_auth(&["ls-remote", &url], None)
            .await
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(*seen.lock().unwrap(), None);
        drop(work);
        let _ = std::fs::remove_dir_all(state);
    }

    #[test]
    fn exact_branch_leases_and_opaque_creation_refusal() {
        assert_eq!(
            force_with_lease("feature/x", ""),
            "--force-with-lease=refs/heads/feature/x:"
        );
        assert_eq!(
            force_with_lease("feature/x", "checked"),
            "--force-with-lease=refs/heads/feature/x:checked"
        );
        let Verdict::Refused(denied) = create_refusal("refs/heads/topic") else {
            panic!()
        };
        assert_eq!(denied[0].line(), "git-acl: denied: refs/heads/topic: branch: cannot create branch from the supplied source");
    }

    #[test]
    fn shallow_linear_chain_validation_enforces_grounding_and_excludes_pushed_shallow() {
        let base = "1111111111111111111111111111111111111111";
        let c1 = "2222222222222222222222222222222222222222";
        let c2 = "3333333333333333333333333333333333333333";
        let stale = "4444444444444444444444444444444444444444";

        // Valid 1-commit and 2-commit chains grounded at base, even with base + stale OIDs in shallow_oids.
        let one = vec![(c1.to_string(), Some(base.to_string()))];
        let two = vec![
            (c1.to_string(), Some(base.to_string())),
            (c2.to_string(), Some(c1.to_string())),
        ];
        assert!(validate_linear_chain(
            base,
            c1,
            &one,
            &[base.to_string(), stale.to_string()]
        ));
        assert!(validate_linear_chain(
            base,
            c2,
            &two,
            &[base.to_string(), stale.to_string()]
        ));

        // Empty commit list rejected.
        assert!(!validate_linear_chain(base, base, &[], &[base.to_string()]));

        // Pushed commit appearing in shallow_oids rejected.
        assert!(!validate_linear_chain(base, c1, &one, &[c1.to_string()]));
        assert!(!validate_linear_chain(
            base,
            c2,
            &two,
            &[base.to_string(), c1.to_string()]
        ));
        assert!(!validate_linear_chain(
            base,
            c2,
            &two,
            &[base.to_string(), c2.to_string()]
        ));

        // Ungrounded parent, missing parent, broken chain, or mismatched tip rejected.
        assert!(!validate_linear_chain(
            base,
            c1,
            &[(c1.to_string(), None)],
            &[base.to_string()]
        ));
        assert!(!validate_linear_chain(
            base,
            c1,
            &[(c1.to_string(), Some(stale.to_string()))],
            &[base.to_string()]
        ));
        assert!(!validate_linear_chain(
            base,
            c2,
            &[
                (c1.to_string(), Some(base.to_string())),
                (c2.to_string(), Some(base.to_string())),
            ],
            &[base.to_string()]
        ));
        assert!(!validate_linear_chain(
            base,
            stale,
            &two,
            &[base.to_string()]
        ));
    }
}
