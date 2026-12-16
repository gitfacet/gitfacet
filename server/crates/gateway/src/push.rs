//! Push handling: full validation by the gateway, local replay, then one conditional upstream
//! write.
//!
//! `GET info/refs?service=git-receive-pack` advertises only the served branch at the
//! identity's view commit SHA for commit H (without push options). `POST git-receive-pack`:
//!
//! 1. size check, command parsing; refuse push options, any ref other than the served branch,
//!    and branch deletion (`branch`);
//! 2. read H, rules at H, identity's view at H, all upstream paths at H, and permission files
//!    at H;
//! 3. temporary bare repo (`state_dir/pushes/`, mode 0700, removed on completion);
//! 4. fetch the pinned view at H (base V);
//! 5. client's old SHA == V, otherwise `fast-forward`;
//! 6. unpack received packfile (`git index-pack`);
//! 7. new commit descends from V (`fast-forward`), single parent per commit (`merge`);
//! 8. per-commit changes, oldest to newest, checked by `acl::push_policy::check_push`
//!    (all-or-nothing);
//! 9. write: each commit is replayed onto H's full tree (same author, dates, and message;
//!    first parent H) in a repository borrowing only the temporary push objects and the local
//!    reference objects. The replay repository pushes once, directly to the upstream URL, with
//!    `--force-with-lease=refs/heads/<branch>:<H>` and no retry or force override.
//! 10. after any write attempt (succeeded, failed, or interrupted), read the upstream tip G
//!     back, uncached, with retries, 10 s in all (#83). G is the written commit C or descends
//!     from it (bounded ancestry check in the replay repo) → accepted; a view of C that differs
//!     from the client's commit only adds a warning. The write failed and G is past H without
//!     C, or G is H (read twice) with an explicit upstream answer — the upstream's own status
//!     line for the branch ([`upstream_refusal`]) → `upstream` (never upstream's raw message),
//!     with an explanation chosen by
//!     `acl::push_policy::classify_upstream_failure` (#23) from that status line only:
//!     conflict, service-token permissions, upstream rule, or unknown cause. Anything
//!     else (G unreadable or not related within the bounds, a failed write without answer, C
//!     missing after a write reported ok) → failed status with the fixed line "push outcome
//!     unknown", never a refusal.
//!
//! Keepalive (#85, like Git's `receive.keepAlive`): steps 2 to 10 run after the body is fully
//! read. With side-band negotiated and `GITACL_PUSH_KEEPALIVE_SECS` > 0, they run in their own
//! task (holding the push permit); if they last longer than the interval, the response starts
//! (HTTP 200) with the empty side-band packet [`KEEPALIVE`], repeated at each interval, then the
//! final status. An error response produced after that start is sent as a failed Git status
//! carrying its fixed `git-acl: ` line ([`relayable`]). Dropping the response (client gone,
//! shutdown deadline) aborts the task before the upstream write starts, as a dropped handler
//! was cancelled before; after that, the task runs to its outcome and logs it ([`PushTask`]).

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};

use acl::push_policy::{
    check_push, classify_upstream_failure, needs_text, render_refusals, Change, Code, Entry,
    PushCommit, PushContext, Refusal, UpstreamFailure, MAX_RIGHTS_FILE_BYTES, MODE_GITLINK,
};
use anyhow::{bail, Context, Result};
use axum::body::Body;
use axum::http::{header, HeaderMap, Request, Response, StatusCode};
use gitacl_core::gitcmd::{self, Input};
use gitacl_core::{
    is_commit_id, private_dir, AclStore, AuthenticatedIdentity, IdentityProvider, JoshRuntime,
    PolicyStore, RepoSession, RulesError, Secret, TenantContext, TenantResolver,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::limits::{PushPermit, PUSH_RETRY_AFTER_SECS};
use crate::pktline;
use crate::proxy::{
    advertisement_caps, bad_gateway, log_id, no_store, text, unavailable, App, ACCESS_DENIED,
};
use crate::telemetry::{self, Phase, PhaseOutcome};

/// Declared length of Git's pre-flight request (body `0000`).
const PREFLIGHT_LEN: u64 = 4;
const ZERO_ID: &str = "0000000000000000000000000000000000000000";
/// Explicit bound for branch names accepted by receive-pack. Git permits longer refnames,
/// while the gateway keeps names bounded before they enter URLs, logs, or CAS arguments.
const MAX_BRANCH_NAME_BYTES: usize = 255;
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
/// Warning sent with an accepted push whose view of the written commit is not the client's commit.
const VIEW_DIFFERS: &str = "git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run git pull --rebase before your next push";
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
/// Bytes at most written by the ancestry fetch (#83): file size limit set on the git process
/// and its children (`RLIMIT_FSIZE`), objects kept in a single pack (`fetch.unpackLimit=1`),
/// so the limit bounds the whole download. Beyond it, git is stopped and the outcome is unknown.
#[cfg(test)]
const ANCESTRY_MAX_BYTES: u64 = 50 << 20;

impl<T, I, P, J> App<T, I, P, J>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    J: JoshRuntime + 'static,
{
    fn resolve_branch_person(acl: &acl::Acl, identity: &AuthenticatedIdentity) -> Option<String> {
        let claimed = acl::Claimed {
            issuer: identity.issuer.as_deref(),
            subject: &identity.external_subject,
            email: identity.email.as_deref(),
            derived: &identity.person,
            machine: identity.machine,
        };
        acl.resolve_person(claimed)
            .ok()
            .map(|person| person.name().to_string())
    }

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
        let mut refs: Vec<(String, Option<String>)> = Vec::new();
        let mut listed = 0usize;
        let mut caps = String::new();
        for (branch, head) in snapshot.heads {
            let acl = match self.gw.policy.rules_at(s, &head).await {
                Ok(acl) => acl,
                Err(e) if branch != s.tenant.default_branch() => {
                    if matches!(e, RulesError::Invalid { .. }) {
                        let _ = self
                            .rules_failure_scoped(s, &identity.person, &e, false)
                            .await;
                        continue;
                    }
                    return self
                        .rules_failure_scoped(s, &identity.person, &e, false)
                        .await;
                }
                Err(e) => return self.rules_failure(s, &identity.person, &e).await,
            };
            let person = match Self::resolve_branch_person(&acl, identity) {
                Some(person) => person,
                None => continue,
            };
            listed += 1;
            let filter = match self.filter_at_branch(s, &person, &head, &branch).await {
                Ok(Some(filter)) => filter,
                Ok(None) => continue,
                Err(r) => return r,
            };
            let adv = match self
                .pinned_advertisement_for_branch(s, &person, &head, &filter, &branch)
                .await
            {
                Ok(a) => a,
                Err(r) => return r,
            };
            if caps.is_empty() {
                caps = advertisement_caps(&adv.body);
            }
            if let Some(tip) = adv.tip {
                refs.push((branch, Some(tip)));
            }
        }
        if refs.is_empty() {
            return if listed == 0 {
                text(StatusCode::FORBIDDEN, ACCESS_DENIED)
            } else {
                text(
                    StatusCode::FORBIDDEN,
                    "git-acl: no access to this repository",
                )
            };
        }
        let refs: Vec<(&str, Option<&str>)> = refs
            .iter()
            .map(|(branch, tip)| (branch.as_str(), tip.as_deref()))
            .collect();
        tracing::info!(identity = %log_id(&identity.person), tenant = %s.tenant.id, branches = refs.len(), rest = %"info/refs", "push: advertise");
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
                    ),
                ))
                .unwrap(),
        )
    }

    /// Admission of a push (#81), called by [`App::handle`] as soon as the identity and the
    /// workspace are known: before josh-proxy, the tip read and the body, so that an extra push
    /// is refused at once and never waits behind a read. In this order:
    ///
    /// 1. Directory, **from memory only**: if the rules at the tip last read are in the cache
    ///    and the identity is absent from `.org/users.yaml`, the same `403` as [`App::person`],
    ///    before any limit or permit. If they are not in memory, nothing is loaded here: the
    ///    request continues and [`App::person`] checks it after the josh lease, as before.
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
        // Admission can reject from memory only when every known branch has cached rules and
        // every cached branch rejects the identity. An uncached head keeps the full check open.
        if let Some((snapshot, _)) = self.last_branches.lock().unwrap().get(&repo) {
            let mut all_cached = true;
            let mut any_allowed = false;
            let mut first_denial = None;
            for head in snapshot.heads.values() {
                match self.gw.policy.cached_rules(&repo, head) {
                    Some(Ok(acl)) => match Self::name_in(&acl, identity) {
                        Ok(_) => any_allowed = true,
                        Err(response) => {
                            first_denial.get_or_insert(response);
                        }
                    },
                    _ => all_cached = false,
                }
            }
            if all_cached && !any_allowed {
                if let Some(response) = first_denial {
                    return Err(response);
                }
            }
        }
        let declared = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let preflight = post && declared == Some(PREFLIGHT_LEN);
        let key = format!(
            "{}\u{0}{}\u{0}{}",
            tenant.id,
            identity.issuer.as_deref().unwrap_or(""),
            identity.external_subject
        );
        if let Err(wait) = self.limits.check_push(&key) {
            tracing::info!(identity = %log_id(&identity.person), "push refused: rate limit");
            let branch_ref = format!("refs/heads/{}", tenant.default_branch());
            return Err(retry_later(
                StatusCode::TOO_MANY_REQUESTS,
                &Refusal::with(branch_ref, Code::RateLimit, TOO_MANY).line(),
                wait.as_secs().max(1),
            ));
        }
        if !post || preflight {
            return Ok(None);
        }
        let permit = self
            .limits
            .try_push_for_repo(tenant.cache_key().as_str())
            .ok_or_else(|| {
                tracing::info!(identity = %log_id(&identity.person), "push refused: too many concurrent pushes");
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
            tracing::info!(identity = %log_id(&user), "push too large (declared Content-Length)");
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
        let may_write = match app.may_write_somewhere(s, identity).await {
            Ok(w) => w,
            Err(r) => return r,
        };
        let work = match Work::new(&app.gw.cfg.state_dir, josh_secret(app, s)).await {
            Ok(w) => w,
            Err(_e) => {
                tracing::error!(identity = %log_id(&user), "push failed: processing error");
                return bad_gateway();
            }
        };
        let cap = if may_write {
            limit
        } else {
            limit.min(NO_WRITE_BODY_CAP)
        };
        let refuse_no_write = |branch_ref: &str| {
            text(
                StatusCode::FORBIDDEN,
                &Refusal::new(branch_ref, Code::Unauthorized).line(),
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
                tracing::info!(identity = %log_id(&user), "push refused: no write permission (body not read)");
                return refuse_no_write(&branch_ref);
            }
            Err(BodyError::TooBig) => {
                tracing::info!(identity = %log_id(&user), "push too large");
                return too_big(&branch_ref);
            }
            Err(BodyError::Io(_e)) => {
                tracing::info!(identity = %log_id(&user), "push interrupted: request body error");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        }
        let plain_path = if gzip {
            let plain = work.dir.join("incoming.plain");
            let (src, dst) = (raw_path.clone(), plain.clone());
            match tokio::task::spawn_blocking(move || gunzip_file(&src, &dst, cap)).await {
                Ok(Ok(())) => {}
                Ok(Err(BodyError::TooBig)) if !may_write => return refuse_no_write(&branch_ref),
                Ok(Err(BodyError::TooBig)) => return too_big(&branch_ref),
                Ok(Err(BodyError::Io(_e))) => {
                    tracing::info!(identity = %log_id(&user), "unreadable push: request body error");
                    return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
                }
                Err(_e) => {
                    tracing::error!(identity = %log_id(&user), "decompression failed: input error");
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
                tracing::error!(identity = %log_id(&user), "push body unreadable: filesystem error");
                return bad_gateway();
            }
        };
        let head_bytes = match read_head(&plain_path, COMMANDS_SLACK) {
            Ok(b) => b,
            Err(_e) => {
                tracing::error!(identity = %log_id(&user), "push body unreadable: filesystem error");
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
                tracing::info!(identity = %log_id(&user), "unreadable push: request body error");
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
            refs: request.commands.iter().map(|c| c.name.clone()).collect(),
        };
        if pack.len > app.gw.cfg.max_push_bytes {
            let refs: Vec<Refusal> = request
                .commands
                .iter()
                .map(|c| Refusal::new(c.name.clone(), Code::PushTooLarge))
                .collect();
            return outcome.respond(&refs);
        }

        // 1. Commands. Namespace and cardinality are checked before any pack is indexed or
        // upstream state is consulted. The branch name itself is already client supplied, while
        // no hidden OID, path, or rule detail is used in these refusals.
        let mut refusals = Vec::new();
        if request.push_options {
            refusals.push(Refusal::with(
                branch_ref.clone(),
                Code::Branch,
                "push options are not accepted",
            ));
        }
        if request.commands.len() != 1 {
            refusals.push(Refusal::with(
                request
                    .commands
                    .first()
                    .map(|c| c.name.clone())
                    .unwrap_or(branch_ref.clone()),
                Code::Branch,
                "only one branch command per push is accepted",
            ));
        }
        for c in &request.commands {
            if command_branch(&c.name).is_none() {
                refusals.push(invalid_branch_ref(&c.name));
            }
        }
        if request.shallow && refusals.is_empty() {
            refusals.push(Refusal::new(branch_ref.clone(), Code::FastForward));
        }
        if !refusals.is_empty() {
            tracing::info!(identity = %log_id(&user), "push refused: {}", codes(&refusals));
            return outcome.respond(&refusals);
        }
        let command = request.commands[0].clone();
        let target_branch = command_branch(&command.name).expect("validated command branch");
        if command.is_delete() && target_branch == s.tenant.default_branch() {
            return outcome.respond(&[Refusal::with(
                command.name,
                Code::Branch,
                "the default branch cannot be deleted",
            )]);
        }
        // Count only a push whose body and command have passed the cheap checks above. The
        // admission check was deliberately non-recording, so a saturated permit or malformed
        // body cannot consume the identity's minute quota. A concurrent push may win the race
        // between the check and this recording step, in which case this push is refused before
        // any upstream write and the permit is released with the response.
        if let Some(key) = rate_key {
            if let Err(_wait) = app.limits.allow_push(&key) {
                tracing::info!(identity = %log_id(&user), "push refused: rate limit");
                return outcome.respond(&[Refusal::with(branch_ref, Code::RateLimit, TOO_MANY)]);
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
                .process(s, user, identity, &command, work, &pack)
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
                app.process(&s, &who, &caller, &command, work, &pack).await
            }),
        );
        tokio::select! {
            biased;
            done = &mut task => return done.response(&outcome),
            _ = tokio::time::sleep_until((body_done + every).into()) => {}
        }
        tracing::info!(identity = %log_id(&user), "push: processing longer than the keepalive interval, response started");
        Streamed::response(task, every, outcome, received)
    }

    /// Validation and write ([`App::run_push`]), timed as `push.run`, with its log line; the
    /// result as a [`Finished`], rendered by the caller as a whole response or after keepalive
    /// packets.
    async fn process(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        command: &pktline::RefCommand,
        work: Work,
        pack: &PackFile,
    ) -> Finished {
        self.record_push(&s.cache_key());
        let pushed = telemetry::timed(
            Phase::PushRun,
            CatchPanic(Box::pin(
                self.run_push(s, user, identity, command, work, pack),
            )),
            |r| match r {
                Ok(Ok(Verdict::Accepted { .. })) => PhaseOutcome::Ok,
                Ok(Ok(Verdict::Refused(_))) => PhaseOutcome::Refused,
                // Write attempted, outcome not established (#83): a failure, never a refusal.
                Ok(Ok(Verdict::Unknown)) => PhaseOutcome::Error,
                Ok(Ok(Verdict::Http(resp))) => PhaseOutcome::of_status(resp.status()),
                Ok(Err(_)) => PhaseOutcome::Error,
                // A panic is a failure too (#85): recorded, then carried on to the caller
                // ([`PushTask`] logs it), without running the panic hook a second time.
                Err(_) => PhaseOutcome::Error,
            },
        )
        .await;
        let pushed = pushed.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        match pushed {
            Ok(Verdict::Accepted { head, new, note }) => {
                tracing::info!(identity = %log_id(&user), tenant = %s.tenant.id, base = %log_id(&head), commit = %log_id(&new), "push accepted");
                let mut messages: Vec<String> = note.iter().map(|n| n.to_string()).collect();
                if let Some(notice) = self.envelope_notice(&s.tenant).await {
                    messages.push(notice);
                }
                Finished::Report {
                    messages,
                    status: Ok(()),
                }
            }
            Ok(Verdict::Unknown) => {
                tracing::warn!(identity = %log_id(&user), tenant = %s.tenant.id, "push outcome unknown");
                let branch = command_branch(&command.name).unwrap_or(s.tenant.default_branch());
                let mut finished = Finished::unknown_for(branch);
                if let Finished::Report { messages, .. } = &mut finished {
                    if let Some(notice) = self.envelope_notice(&s.tenant).await {
                        messages.push(notice);
                    }
                }
                finished
            }
            Ok(Verdict::Refused(r)) => {
                tracing::info!(identity = %log_id(&user), tenant = %s.tenant.id, "push refused: {}", codes(&r));
                let mut finished = Finished::refused(&r);
                if let Finished::Report { messages, .. } = &mut finished {
                    if let Some(notice) = self.envelope_notice(&s.tenant).await {
                        messages.push(notice);
                    }
                }
                finished
            }
            Ok(Verdict::Http(resp)) => Finished::http(resp).await,
            Err(_e) => {
                tracing::error!(identity = %log_id(&user), "push failed: processing error");
                Finished::http(bad_gateway()).await
            }
        }
    }

    /// Whether `user` may write somewhere, from the default branch rules (loaded if not yet
    /// cached) plus any cached rules of other known branches in `last_branches`.
    ///
    /// On a multi-branch repository, if the default branch is read-only for `user` and another
    /// known branch is not yet cached in memory, this fails open (`Ok(true)`) only for the
    /// pre-body `NO_WRITE_BODY_CAP` sizing check (design §2.1 / §6.6); authoritative branch-local
    /// authorization still runs in `run_push` once the target branch is parsed.
    async fn may_write_somewhere(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
    ) -> Result<bool, Response<Body>> {
        let repo = s.cache_key();
        let default_branch = s.tenant.default_branch();
        let mut snapshot = self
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
            None => {
                let head = self.current_head(s).await?;
                snapshot = self
                    .last_branches
                    .lock()
                    .unwrap()
                    .get(&repo)
                    .map(|(snapshot, _)| snapshot);
                head
            }
        };
        let default_acl = match self.gw.policy.rules_at(s, &default_head).await {
            Ok(acl) => acl,
            Err(e) => return Err(self.rules_failure(s, &identity.person, &e).await),
        };
        let default_person = Self::resolve_branch_person(&default_acl, identity);
        if default_person
            .as_deref()
            .is_some_and(|person| default_acl.may_write_somewhere(person))
        {
            return Ok(true);
        }
        let Some(snapshot) = snapshot else {
            return Ok(true);
        };
        if snapshot.heads.is_empty() {
            return Ok(true);
        }
        for (branch, head) in &snapshot.heads {
            if branch == default_branch || head == &default_head {
                continue;
            }
            match self.gw.policy.cached_rules(&repo, head) {
                Some(Ok(acl)) => {
                    if Self::resolve_branch_person(&acl, identity)
                        .as_deref()
                        .is_some_and(|person| acl.may_write_somewhere(person))
                    {
                        return Ok(true);
                    }
                }
                Some(Err(_)) => return Ok(true),
                None => return Ok(true),
            }
        }
        Ok(false)
    }

    async fn run_push(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        cmd: &pktline::RefCommand,
        work: Work,
        pack: &PackFile,
    ) -> Result<Verdict> {
        let app = self;
        let branch_ref = cmd.name.clone();
        // The body and pack have already been read at this point. Queue only the expensive
        // repository-critical section and share this lock with reference maintenance.
        let queue_started = Instant::now();
        let write_lock = app.gw.policy.push_lock(s);
        let _write_guard = match tokio::time::timeout(
            Duration::from_secs(app.gw.cfg.limits.push_queue_secs),
            write_lock.lock_owned(),
        )
        .await
        {
            Ok(guard) => guard,
            Err(_) => {
                tracing::info!(
                    tenant = %s.tenant.id,
                    queue_wait_ms = queue_started.elapsed().as_millis() as u64,
                    "push refused: repository write queue timeout"
                );
                return Ok(Verdict::Http(retry_later(
                    StatusCode::SERVICE_UNAVAILABLE,
                    TOO_MANY_QUEUED,
                    30,
                )));
            }
        };
        let queue_wait_ms = queue_started.elapsed().as_millis() as u64;
        tracing::debug!(
            tenant = %s.tenant.id,
            queue_wait_ms,
            "push acquired repository write lock"
        );
        let refuse = |code: Code| {
            Ok(Verdict::Refused(vec![Refusal::new(
                branch_ref.clone(),
                code,
            )]))
        };

        let check_started = Instant::now();
        // 2. Base commit H_B, rules, view, upstream paths, permission files. The branch
        // snapshot is read under the same repository lock as the eventual write, so unrelated
        // branches do not share a false lease.
        let target_branch = command_branch(&cmd.name).context("validated branch command")?;
        let snapshot = match app.gw.policy.branches_locked(s).await {
            Ok(snapshot) => snapshot,
            Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
        };
        let max_branches = app.gw.cfg.reference.max_branches;
        if snapshot.heads.len() > max_branches {
            tracing::error!(
                tenant = %s.tenant.id,
                branches = snapshot.heads.len(),
                branches_limit = max_branches,
                "ALERT branches ceiling"
            );
            return Ok(Verdict::Http(unavailable()));
        }
        let head = match snapshot.heads.get(target_branch) {
            Some(head) => head.clone(),
            None if cmd.old == ZERO_ID && !cmd.is_delete() => {
                return app
                    .run_branch_creation(s, user, identity, cmd, work, pack, snapshot)
                    .await;
            }
            None => {
                // An update or deletion of an absent branch has the same generic refusal as an
                // unauthorized healthy branch. The branch name is the only client-known value.
                return Ok(Verdict::Refused(vec![Refusal::new(
                    branch_ref.clone(),
                    Code::Unauthorized,
                )]));
            }
        };
        if cmd.is_delete() {
            return app
                .run_branch_deletion(s, user, identity, cmd, head, snapshot)
                .await;
        }
        let acl = match app.gw.policy.rules_at(s, &head).await {
            Ok(a) => a,
            Err(e) => {
                return Ok(Verdict::Http(
                    app.rules_failure_scoped(
                        s,
                        user,
                        &e,
                        target_branch == s.tenant.default_branch(),
                    )
                    .await,
                ))
            }
        };
        let branch_user = match Self::resolve_branch_person(&acl, identity) {
            Some(person) => person,
            None => return refuse(Code::Unauthorized),
        };
        let filter = match app
            .filter_at_branch(s, &branch_user, &head, target_branch)
            .await
        {
            Ok(Some(f)) => f,
            Ok(None) => return refuse(Code::Unauthorized),
            Err(r) => return Ok(Verdict::Http(r)),
        };
        let upstream_paths = match app.gw.policy.all_paths_at(s, &head).await {
            Ok(p) => p,
            Err(e) => {
                return Ok(Verdict::Http(
                    app.rules_failure_scoped(
                        s,
                        user,
                        &e,
                        target_branch == s.tenant.default_branch(),
                    )
                    .await,
                ))
            }
        };
        let base_rights = match app.gw.policy.rights_files_at(s, &head).await {
            Ok(f) => f,
            Err(e) => {
                return Ok(Verdict::Http(
                    app.rules_failure_scoped(
                        s,
                        user,
                        &e,
                        target_branch == s.tenant.default_branch(),
                    )
                    .await,
                ))
            }
        };
        // Publish the checked head into `last_head` only for the default branch after its base
        // rules have loaded; non-default branch tips must never replace the default-branch cache
        // read by `App::person`, `/status`, and `/ready`.
        if target_branch == s.tenant.default_branch() {
            app.last_head
                .lock()
                .unwrap()
                .insert(s.cache_key(), (head.clone(), Instant::now()));
        }

        // 3. Temporary repo (created before reading body): identity's view and pushed objects
        // only, never unfiltered H.
        let pinned = git_url(&s.pinned_url(&head, &filter));

        // 4. Identity's view at H.
        let adv = match app
            .pinned_advertisement_for_branch(s, &branch_user, &head, &filter, target_branch)
            .await
        {
            Ok(a) => a,
            Err(r) => return Ok(Verdict::Http(r)),
        };
        let base = adv.tip.clone();
        if let Some(v) = &base {
            let refspec = format!("+refs/heads/_{head}:refs/heads/base");
            work.run(&[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                &pinned,
                &refspec,
            ])
            .await
            .context("fetching pinned view")?;
            let got = work.run(&["rev-parse", "refs/heads/base"]).await?;
            if got.trim() != v {
                bail!("fetched view {} differs from advertisement {v}", got.trim());
            }
        }

        // 5. Old SHA == view at H.
        let expected_old = base.clone().unwrap_or_else(|| ZERO_ID.to_string());
        if cmd.old != expected_old {
            return refuse(Code::FastForward);
        }

        // 6. Received packfile: valid objects (`--strict`), bounded size, and everything
        // referenced by the new commit must be present (SEC-03).
        let bad_pack = || {
            Ok(Verdict::Refused(vec![Refusal::with(
                branch_ref.clone(),
                Code::Format,
                BAD_PACK,
            )]))
        };
        if pack.len > 0 {
            if let Err(_e) = work.index_pack(pack, app.gw.cfg.max_push_bytes).await {
                tracing::info!(identity = %log_id(&user), "pack rejected: invalid Git object");
                return bad_pack();
            }
        }
        if work.object_type(&cmd.new).await.as_deref() != Some("commit") {
            return refuse(Code::FastForward);
        }
        if !work.is_complete(&cmd.new, base.as_deref()).await? {
            tracing::info!(identity = %log_id(&user), "pack rejected: missing objects");
            return bad_pack();
        }

        // 7. Ancestry and linear history. Rewrites are restricted to branch-local
        // repository admins on non-default branches and are replayed onto the nearest upstream
        // anchor, never onto the current branch tip H_B.
        let mut replay_base = base.clone();
        let rewrite = match base.as_deref() {
            Some(v) => !work.is_ancestor(v, &cmd.new).await?,
            None => false,
        };
        if rewrite {
            if target_branch == s.tenant.default_branch() || !acl.is_admin(&branch_user) {
                return refuse(Code::FastForward);
            }
            // A rewrite is replayed onto upstream commits, which only a view of the whole tree
            // shares: since ADR-019 a repository admin may not see folders that don't inherit.
            // `filter` is this person's view at H, read above: a history cutoff or a hidden path
            // makes it anything but `:/`, and a failure to compute it was already answered there.
            if filter != acl::ALL {
                return Ok(Verdict::Refused(vec![Refusal::with(
                    branch_ref.clone(),
                    Code::FastForward,
                    REWRITE_NEEDS_FULL_VIEW,
                )]));
            }
            if let Some(path) = app.gw.policy.reference_path(s) {
                work.borrow_objects_from_path(&path.join("objects"))?;
            }
            let upstream_heads: Vec<&str> = snapshot.heads.values().map(String::as_str).collect();
            let mut anchor = None;
            for upstream in &upstream_heads {
                if work.is_ancestor(&cmd.new, upstream).await? {
                    anchor = Some(cmd.new.clone());
                    break;
                }
            }
            if anchor.is_none() {
                let mut args = vec![
                    "rev-list",
                    "--reverse",
                    "--topo-order",
                    "--parents",
                    cmd.new.as_str(),
                    "--not",
                ];
                args.extend(upstream_heads.iter().copied());
                let listing = work.run(&args).await?;
                let mut lines = listing.lines();
                let Some(first) = lines.next() else {
                    return Ok(Verdict::Refused(vec![Refusal::with(
                        branch_ref.clone(),
                        Code::Branch,
                        "orphan history without a common ancestor is not accepted",
                    )]));
                };
                let mut fields = first.split_whitespace();
                let _id = fields.next().context("empty rewrite history")?;
                let parents: Vec<_> = fields.collect();
                if parents.is_empty() {
                    return Ok(Verdict::Refused(vec![Refusal::with(
                        branch_ref.clone(),
                        Code::Branch,
                        "orphan history without a common ancestor is not accepted",
                    )]));
                }
                if parents.len() > 1 {
                    return refuse(Code::Merge);
                }
                for line in lines {
                    let mut fields = line.split_whitespace();
                    let _id = fields.next().context("empty rewrite history")?;
                    if fields.count() != 1 {
                        return refuse(Code::Merge);
                    }
                }
                let parent = parents[0];
                let mut has_upstream_ancestor = false;
                for upstream in &upstream_heads {
                    if work.is_ancestor(parent, upstream).await? {
                        has_upstream_ancestor = true;
                        break;
                    }
                }
                if !has_upstream_ancestor {
                    return Ok(Verdict::Refused(vec![Refusal::with(
                        branch_ref.clone(),
                        Code::Branch,
                        "orphan history without a common ancestor is not accepted",
                    )]));
                }
                anchor = Some(parent.to_string());
            }
            let anchor = anchor.expect("rewrite anchor checked above");
            replay_base = Some(anchor.clone());
            if anchor == cmd.new {
                let anchor_acl = match app.gw.policy.rules_at(s, &anchor).await {
                    Ok(acl) => acl,
                    Err(_) => return refuse(Code::Branch),
                };
                if anchor_acl.admins.is_empty() {
                    return refuse(Code::Unauthorized);
                }
            }
        }
        let mut list = vec![
            "rev-list",
            "--reverse",
            "--topo-order",
            "--parents",
            cmd.new.as_str(),
        ];
        let not_base;
        if let Some(v) = &replay_base {
            not_base = format!("^{v}");
            list.push(&not_base);
        }
        let listing = work.run(&list).await?;
        let mut commits: Vec<(String, Option<String>)> = Vec::new();
        for (i, line) in listing.lines().enumerate() {
            let mut ids = line.split(' ');
            let id = ids.next().context("empty rev-list")?.to_string();
            let parents: Vec<&str> = ids.collect();
            match parents.len() {
                1 => commits.push((id, Some(parents[0].to_string()))),
                0 if replay_base.is_none() && i == 0 => commits.push((id, None)),
                _ => return refuse(Code::Merge),
            }
        }
        if commits.is_empty() && !rewrite {
            // Nothing new: client already advertises the view.
            return refuse(Code::FastForward);
        }

        // 8. Changes, all-or-nothing validation.
        let mut pushed = Vec::with_capacity(commits.len());
        for (id, parent) in &commits {
            pushed.push(PushCommit {
                id: id.clone(),
                changes: work.changes(parent.as_deref(), id).await?,
            });
        }
        let ctx = PushContext {
            user: &branch_user,
            base: &acl,
            base_rights: &base_rights,
            upstream_paths: &upstream_paths,
            max_file_bytes: app.gw.cfg.max_file_bytes,
        };
        let refusals = check_push(&ctx, &pushed);
        if !refusals.is_empty() {
            return Ok(Verdict::Refused(refusals));
        }

        // 9. Replay onto H in a second repo (SEC-03): unfiltered H never enters the first.
        // Guardrail: every replayed object exists in the first repo (identity's view + pushed
        // objects, complete per step 6).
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
        let replay = Work::new(&app.gw.cfg.state_dir, upstream_secret(s)).await?;
        replay.borrow_objects_of(&work)?;
        let reference_path = app
            .gw
            .policy
            .reference_path(s)
            .context("reference repository unavailable for replay")?;
        replay.borrow_objects_from_path(&reference_path.join("objects"))?;
        // Keep the first repo alive: the second borrows its objects.
        let _first = work;
        let work = replay;
        // The replay repository borrows the checked base from the local reference repository.
        // It never contacts josh. Managed mode resolves the real upstream URL from
        // `ReferenceGitService`; composed/reference-backed mode uses the policy source's real
        // upstream URL so upstream writes remain direct CAS writes in both topologies.
        let direct_upstream = if app.managed_reference() {
            let service = app
                .gw
                .reference_git
                .as_ref()
                .context("managed reference service unavailable")?;
            Some(
                service
                    .upstream_repo_url(&s.tenant)
                    .context("real upstream URL unavailable")?,
            )
        } else {
            app.gw.policy.upstream_url(s)
        };
        let direct_write = direct_upstream.is_some();
        let write_upstream = git_url(direct_upstream.as_deref().unwrap_or(&s.repo_url()));
        work.run(&["update-ref", "refs/heads/upstream", &head])
            .await
            .context("installing checked base")?;
        let replay_started = Instant::now();
        let replay_parent = if rewrite {
            replay_base.as_deref().unwrap_or(&head)
        } else {
            &head
        };
        let tip = telemetry::timed(
            Phase::PushReplay,
            work.replay_on(replay_parent, &pushed),
            |r| {
                if r.is_ok() {
                    PhaseOutcome::Ok
                } else {
                    PhaseOutcome::Error
                }
            },
        )
        .await?;
        let replay_ms = replay_started.elapsed().as_millis() as u64;
        let target = format!("{tip}:refs/heads/{target_branch}");
        // Condition Git's ref update on `refs/heads/<branch> == H` (catching both prior rollbacks
        // and advances before sending any packfile). Still confirm via read-back below: `(stale
        // info)` settles conflicts cleanly, while a positive read-back (`Tip`/`Descendant`) still
        // accepts if the exact same commit landed concurrently.
        let lease_arg = force_with_lease(target_branch, &head);
        // Full output kept for the decision (#83) and debug logs, never sent to the client. A
        // failed or interrupted call (timeout, josh gone) is a write attempt too: the upstream
        // may have applied it. `--porcelain`: one machine-readable status line per ref.
        // From here, a streamed push runs to its outcome even if its client leaves (#85); a push
        // whose response was dropped just before stops here, nothing written: its task is being
        // aborted, which takes effect at this await (nothing recorded, as for any cancellation).
        if !write_starting() {
            tracing::info!(identity = %log_id(&user), tenant = %s.tenant.id, "push cancelled before the upstream write: nothing written");
            return std::future::pending().await;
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
                tracing::warn!(identity = %log_id(&user), tenant = %s.tenant.id, head = %log_id(&head), "write call to upstream failed");
                tracing::debug!(
                    tenant = %s.tenant.id,
                    "write call failed: upstream transport error"
                );
                WriteCall::failed()
            }
        };
        let write_ms = write_started.elapsed().as_millis() as u64;
        if !write.ok && !write.stderr.is_empty() {
            // At warn level, only HTTP status codes reported by josh: the upstream response body
            // is free-form text (T-FUITE-04, SEC-25).
            tracing::warn!(identity = %log_id(&user), tenant = %s.tenant.id, head = %log_id(&head), answered = write.refusal.is_some(), "write rejected by josh: upstream response error");
        }

        // 10. The upstream decides (#83): read its tip back, whatever the write call returned.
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
                relate_read_back_tip_mode(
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
                    rewrite,
                    target_branch == s.tenant.default_branch(),
                )
                .await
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
            tenant = %s.tenant.id,
            x = %log_id(&head),
            c = %log_id(&tip),
            base = %log_id(&head),
            replayed = %log_id(&tip),
            outcome = ?done.outcome,
            queue_wait_ms,
            check_ms,
            replay_ms,
            write_ms,
            read_back_ms,
            bytes_sent = pack.len,
            "push outcome"
        );
        let after = done.after.as_deref().unwrap_or("unreadable");
        evict_refused_token(&write, done.outcome, &s.tenant.id, &s.tenant.repo, || {
            app.gw.tenants.upstream_denied(&s.tenant)
        })
        .await;
        match done.outcome {
            PushOutcome::Accepted => {
                if !write.ok {
                    tracing::warn!(
                        identity = %log_id(&user), tenant = %s.tenant.id, base = %log_id(&head), tip = %log_id(&tip), after = %log_id(&after),
                        "write call failed but the upstream tip contains the replayed commit: push accepted"
                    );
                }
                if done.seen == Observed::Descendant {
                    tracing::info!(identity = %log_id(&user), tenant = %s.tenant.id, tip = %log_id(&tip), after = %log_id(&after), "replayed commit already below a newer upstream tip");
                }
                if done.after.is_some() {
                    match app.gw.policy.branches(s).await {
                        Ok(snapshot) => app.remember_branches(s, snapshot),
                        Err(_) => {
                            app.mark_rules_unavailable();
                            tracing::warn!(
                                tenant = %s.tenant.id,
                                branch = target_branch,
                                "reference repository synchronization unavailable after accepted push"
                            );
                        }
                    }
                } else {
                    app.mark_rules_unavailable();
                }
                drop(_write_guard);
                let note = app
                    .view_check(s, &branch_user, &tip, &cmd.new, target_branch)
                    .await;
                Ok(Verdict::Accepted {
                    head,
                    new: cmd.new.clone(),
                    note,
                })
            }
            PushOutcome::Unknown => Ok(Verdict::Unknown),
            PushOutcome::Refused { .. } => {
                // A refusal caused by a moved main must publish the fetched head and its rules
                // before the client receives `fetch first`. Fail closed if parsing the new rules
                // is unavailable, while retaining the truthful refusal outcome.
                let mut code = Code::Upstream;
                if done.failure == UpstreamFailure::Conflict {
                    if matches!(done.outcome, PushOutcome::Refused { head_moved: true }) {
                        if let Some(after) = done.after.as_deref() {
                            if after == head {
                                code = Code::FastForward;
                            } else if let Ok(snapshot) = app.gw.policy.branches(s).await {
                                if snapshot
                                    .heads
                                    .get(target_branch)
                                    .is_some_and(|got| got == after)
                                {
                                    app.remember_branches(s, snapshot);
                                    code = Code::FastForward;
                                }
                            }
                        }
                    } else if done.after.is_some() {
                        // An explicit `non-fast-forward`/`stale info` status with G still at X
                        // needs no head switch, but it has the same standard Git reason.
                        code = Code::FastForward;
                    }
                }
                let cause = done.failure.cause();
                tracing::warn!(
                    identity = %log_id(&user), tenant = %s.tenant.id, cause,
                    "write rejected by upstream"
                );
                tracing::debug!(
                    tenant = %s.tenant.id, cause,
                    "git push output: sanitized upstream failure"
                );
                let refusal = if code == Code::FastForward {
                    Refusal::new(branch_ref, Code::FastForward)
                } else if done.failure == UpstreamFailure::Conflict {
                    Refusal::with(
                        branch_ref,
                        code,
                        format!(
                            "{target_branch} changed during the push: run git pull --rebase and push again"
                        ),
                    )
                } else {
                    Refusal::with(branch_ref, code, done.failure.explanation())
                };
                Ok(Verdict::Refused(vec![refusal]))
            }
        }
    }

    /// Deletes a non-default branch after branch-local repository admin authorization and a fresh
    /// exact lease. Absence, hidden branches, and healthy unauthorized branches intentionally
    /// share the same refusal line.
    async fn run_branch_deletion(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        cmd: &pktline::RefCommand,
        head: String,
        _snapshot: gitacl_core::BranchSnapshot,
    ) -> Result<Verdict> {
        let branch = command_branch(&cmd.name).context("validated branch command")?;
        if branch == s.tenant.default_branch() {
            return Ok(Verdict::Refused(vec![Refusal::with(
                cmd.name.clone(),
                Code::Branch,
                "the default branch cannot be deleted",
            )]));
        }
        let unauthorized = || {
            Ok(Verdict::Refused(vec![Refusal::new(
                cmd.name.clone(),
                Code::Unauthorized,
            )]))
        };
        let acl = match self.gw.policy.rules_at(s, &head).await {
            Ok(acl) => acl,
            Err(e @ RulesError::Invalid { .. }) => {
                return Ok(Verdict::Http(
                    self.rules_failure_scoped(s, user, &e, false).await,
                ))
            }
            Err(e) => {
                return Ok(Verdict::Http(
                    self.rules_failure_scoped(s, user, &e, false).await,
                ))
            }
        };
        let branch_user = match Self::resolve_branch_person(&acl, identity) {
            Some(person) => person,
            None => return unauthorized(),
        };
        if !acl.is_admin(&branch_user) {
            return unauthorized();
        }
        let filter = match self.filter_at_branch(s, &branch_user, &head, branch).await {
            Ok(Some(filter)) => filter,
            Ok(None) => return unauthorized(),
            Err(r) => return Ok(Verdict::Http(r)),
        };
        let adv = match self
            .pinned_advertisement_for_branch(s, &branch_user, &head, &filter, branch)
            .await
        {
            Ok(adv) => adv,
            Err(r) => return Ok(Verdict::Http(r)),
        };
        if cmd.old != adv.tip.clone().unwrap_or_else(|| ZERO_ID.to_string()) {
            return Ok(Verdict::Refused(vec![Refusal::new(
                cmd.name.clone(),
                Code::FastForward,
            )]));
        }
        let work = Work::new(&self.gw.cfg.state_dir, upstream_secret(s)).await?;
        let direct_upstream = if self.managed_reference() {
            let service = self
                .gw
                .reference_git
                .as_ref()
                .context("managed reference service unavailable")?;
            Some(
                service
                    .upstream_repo_url(&s.tenant)
                    .context("real upstream URL unavailable")?,
            )
        } else {
            self.gw.policy.upstream_url(s)
        };
        let direct_write = direct_upstream.is_some();
        let write_upstream = git_url(direct_upstream.as_deref().unwrap_or(&s.repo_url()));
        let lease_arg = force_with_lease(branch, &head);
        let push_args = [
            "push",
            "--porcelain",
            "--no-verify",
            &lease_arg,
            &write_upstream,
            &format!(":refs/heads/{branch}"),
        ];
        if !write_starting() {
            return std::future::pending().await;
        }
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
                branch,
            ),
            Err(_) => WriteCall::failed(),
        };
        let deadline = Instant::now() + READ_BACK_BUDGET;
        let mut same_head_reads = 0u32;
        let mut last_present = None;
        let mut after_absent = false;
        loop {
            if let Ok(after) = self.gw.policy.branches_only(s).await {
                let present = after.heads.get(branch).cloned();
                last_present = present.clone();
                if present.is_none() {
                    after_absent = true;
                    break;
                }
                same_head_reads = if present.as_deref() == Some(head.as_str()) {
                    same_head_reads + 1
                } else {
                    0
                };
                if present.as_deref() != Some(head.as_str()) {
                    break;
                }
                if !write.ok && write.refusal.is_some() && same_head_reads >= REFUSAL_READS {
                    break;
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(if same_head_reads > 0 {
                REFUSAL_READ_GAP
            } else {
                READ_BACK_FIRST_DELAY
            })
            .await;
        }
        let outcome = if after_absent {
            PushOutcome::Accepted
        } else {
            PushOutcome::Unknown
        };
        evict_refused_token(&write, outcome, &s.tenant.id, &s.tenant.repo, || {
            self.gw.tenants.upstream_denied(&s.tenant)
        })
        .await;
        if last_present
            .as_deref()
            .is_some_and(|got| got != head.as_str())
        {
            return Ok(Verdict::Refused(vec![Refusal::new(
                cmd.name.clone(),
                Code::FastForward,
            )]));
        }
        if after_absent {
            if let Ok(snapshot) = self.gw.policy.branches(s).await {
                self.remember_branches(s, snapshot);
            }
            return Ok(Verdict::Accepted {
                head,
                new: ZERO_ID.to_string(),
                note: None,
            });
        }
        if !write.ok && write.refusal.is_some() {
            let failure = write
                .refusal
                .as_deref()
                .map(|reason| {
                    classify_upstream_failure(
                        reason,
                        last_present
                            .as_deref()
                            .is_some_and(|got| got != head.as_str()),
                    )
                })
                .unwrap_or(UpstreamFailure::Unknown);
            let code = if failure == UpstreamFailure::Conflict {
                Code::FastForward
            } else {
                Code::Upstream
            };
            return Ok(Verdict::Refused(vec![if code == Code::FastForward {
                Refusal::new(cmd.name.clone(), Code::FastForward)
            } else {
                Refusal::with(cmd.name.clone(), code, failure.explanation())
            }]));
        }
        Ok(Verdict::Unknown)
    }

    /// Creates a branch from one of the caller's visible source views. The source selection is
    /// deterministic and the upstream write is create-only (`--force-with-lease=<ref>:`).
    #[allow(clippy::too_many_arguments)]
    async fn run_branch_creation(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        cmd: &pktline::RefCommand,
        work: Work,
        pack: &PackFile,
        snapshot: gitacl_core::BranchSnapshot,
    ) -> Result<Verdict> {
        let branch = command_branch(&cmd.name).context("validated branch command")?;
        let refusal = |code: Code| Ok(Verdict::Refused(vec![Refusal::new(cmd.name.clone(), code)]));
        let branch_limit = self.gw.cfg.reference.max_branches;
        if snapshot.heads.len() >= branch_limit {
            return Ok(Verdict::Refused(vec![Refusal::with(
                cmd.name.clone(),
                Code::Branch,
                "branch limit reached",
            )]));
        }
        let limit = self
            .gw
            .cfg
            .limits
            .branch_creates_per_hour
            .or_else(|| (self.gw.identity.name() != "dev").then_some(10));
        let key = format!(
            "{}\u{0}{}\u{0}{}",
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
                return Ok(Verdict::Refused(vec![Refusal::with(
                    cmd.name.clone(),
                    Code::RateLimit,
                    "too many branch creations, retry later",
                )]));
            }
            events.push(now);
            table.insert(key.clone(), events);
        }

        // Resolve visible source tips. The default branch is considered first, then other
        // advertised views only when required by the requested commit.
        let mut sources: Vec<CreationSource> = Vec::new();
        for (source_branch, source_head) in &snapshot.heads {
            let source_acl = match self.gw.policy.rules_at(s, source_head).await {
                Ok(acl) => acl,
                Err(e) if source_branch != s.tenant.default_branch() => {
                    if matches!(e, RulesError::Invalid { .. }) {
                        let _ = self.rules_failure_scoped(s, user, &e, false).await;
                        continue;
                    }
                    return Ok(Verdict::Http(
                        self.rules_failure_scoped(s, user, &e, false).await,
                    ));
                }
                Err(e) => {
                    return Ok(Verdict::Http(
                        self.rules_failure_scoped(s, user, &e, true).await,
                    ))
                }
            };
            let Some(source_user) = Self::resolve_branch_person(&source_acl, identity) else {
                continue;
            };
            let filter = match self
                .filter_at_branch(s, &source_user, source_head, source_branch)
                .await
            {
                Ok(Some(filter)) => filter,
                Ok(None) => continue,
                Err(r) => return Ok(Verdict::Http(r)),
            };
            let adv = match self
                .pinned_advertisement_for_branch(
                    s,
                    &source_user,
                    source_head,
                    &filter,
                    source_branch,
                )
                .await
            {
                Ok(adv) => adv,
                Err(r) => return Ok(Verdict::Http(r)),
            };
            if let Some(view) = adv.tip {
                sources.push(CreationSource {
                    branch: source_branch.clone(),
                    head: source_head.clone(),
                    filter,
                    view,
                });
            }
        }
        let mut candidates: Vec<CreationSource> = sources
            .iter()
            .filter(|source| source.view == cmd.new)
            .cloned()
            .collect();
        if candidates.is_empty() {
            if pack.len == 0 {
                return refusal(Code::FastForward);
            }
            // Seed the isolated repository with the default-branch view before fixing a thin
            // client pack. This lets `index-pack --fix-thin --strict` resolve the advertised
            // parent without borrowing the reference repository.
            if let Some(source) = sources
                .iter()
                .find(|source| source.branch == s.tenant.default_branch())
            {
                let refspec = format!("+refs/heads/_{}:refs/heads/base", source.head);
                work.run(&[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-write-fetch-head",
                    &git_url(&s.pinned_url(&source.head, &source.filter)),
                    &refspec,
                ])
                .await?;
                let got = work.run(&["rev-parse", "refs/heads/base"]).await?;
                if got.trim() != source.view {
                    return refusal(Code::FastForward);
                }
            }
            // A non-empty creation is checked against visible source views after indexing.
            let mut indexed = work
                .index_pack(pack, self.gw.cfg.max_push_bytes)
                .await
                .is_ok();
            if !indexed {
                for (idx, source) in sources
                    .iter()
                    .filter(|source| source.branch != s.tenant.default_branch())
                    .enumerate()
                {
                    let refspec = format!("+refs/heads/_{}:refs/heads/src-{idx}", source.head);
                    if work
                        .run(&[
                            "fetch",
                            "--quiet",
                            "--no-tags",
                            "--no-write-fetch-head",
                            &git_url(&s.pinned_url(&source.head, &source.filter)),
                            &refspec,
                        ])
                        .await
                        .is_err()
                    {
                        continue;
                    }
                    if work
                        .index_pack(pack, self.gw.cfg.max_push_bytes)
                        .await
                        .is_ok()
                    {
                        indexed = true;
                        break;
                    }
                }
            }
            if !indexed {
                return Ok(Verdict::Refused(vec![Refusal::with(
                    cmd.name.clone(),
                    Code::Format,
                    BAD_PACK,
                )]));
            }
            if work.object_type(&cmd.new).await.as_deref() != Some("commit") {
                return refusal(Code::Branch);
            }
            if !work.is_complete(&cmd.new, None).await? {
                return Ok(Verdict::Refused(vec![Refusal::with(
                    cmd.name.clone(),
                    Code::Format,
                    BAD_PACK,
                )]));
            }
            // Fetch every visible source view into the isolated repository before resolving the
            // strict first-parent relation. No reference-repository alternate is installed here.
            for (idx, source) in sources.iter().enumerate() {
                if !work.has_commit(&source.view).await {
                    let refspec = format!("+refs/heads/_{}:refs/heads/src-{idx}", source.head);
                    work.run(&[
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-write-fetch-head",
                        &git_url(&s.pinned_url(&source.head, &source.filter)),
                        &refspec,
                    ])
                    .await?;
                }
            }
            let mut rev_list = vec![
                "rev-list",
                "--reverse",
                "--topo-order",
                "--parents",
                cmd.new.as_str(),
                "--not",
            ];
            rev_list.extend(sources.iter().map(|source| source.view.as_str()));
            let listing = work.run(&rev_list).await?;
            let mut lines = listing.lines();
            let Some(first) = lines.next() else {
                return refusal(Code::FastForward);
            };
            let mut first_fields = first.split_whitespace();
            let _first_id = first_fields.next().context("empty creation history")?;
            let first_parents: Vec<_> = first_fields.collect();
            if first_parents.is_empty() {
                return Ok(Verdict::Refused(vec![Refusal::with(
                    cmd.name.clone(),
                    Code::Branch,
                    "orphan history without a common ancestor is not accepted",
                )]));
            }
            if first_parents.len() > 1 {
                return refusal(Code::Merge);
            }
            for line in lines {
                let mut fields = line.split_whitespace();
                let _id = fields.next().context("empty creation history")?;
                if fields.count() != 1 {
                    return refusal(Code::Merge);
                }
            }
            let parent = first_parents[0];
            candidates = sources
                .iter()
                .filter(|source| source.view == parent)
                .cloned()
                .collect();
            if candidates.is_empty() {
                let mut has_strict_ancestor = false;
                for source in &sources {
                    if work.is_ancestor(parent, &source.view).await? {
                        has_strict_ancestor = true;
                        break;
                    }
                }
                return refusal(if has_strict_ancestor {
                    Code::FastForward
                } else {
                    Code::Branch
                });
            }
        }
        if candidates.is_empty() {
            return Ok(Verdict::Refused(vec![Refusal::with(
                cmd.name.clone(),
                Code::Branch,
                "orphan history without a common ancestor is not accepted",
            )]));
        }
        let chosen = candidates
            .iter()
            .find(|candidate| candidate.branch == s.tenant.default_branch())
            .cloned()
            .or_else(|| {
                candidates
                    .windows(2)
                    .all(|pair| pair[0].head == pair[1].head)
                    .then(|| candidates[0].clone())
            });
        let Some(chosen) = chosen else {
            return Ok(Verdict::Refused(vec![Refusal::with(
                cmd.name.clone(),
                Code::Branch,
                "source branch is ambiguous",
            )]));
        };
        let source_head = chosen.head.clone();
        let source_filter = chosen.filter.clone();
        let source_view = chosen.view.clone();
        let acl = match self.gw.policy.rules_at(s, &source_head).await {
            Ok(acl) => acl,
            Err(e) => {
                return Ok(Verdict::Http(
                    self.rules_failure_scoped(
                        s,
                        user,
                        &e,
                        chosen.branch == s.tenant.default_branch(),
                    )
                    .await,
                ))
            }
        };
        let Some(source_user) = Self::resolve_branch_person(&acl, identity) else {
            return refusal(Code::Unauthorized);
        };
        if !acl.may_write_somewhere(&source_user) {
            return refusal(Code::Unauthorized);
        }
        let (target, push_work, source_ref) = if cmd.new == source_view {
            // The filtered client repository may not contain H_S when V_S != H_S. A dedicated
            // replay repository borrows only the private reference objects, then exposes H_S as
            // a local ref for the create-only push.
            let replay = Work::new(&self.gw.cfg.state_dir, upstream_secret(s)).await?;
            let reference_path = self
                .gw
                .policy
                .reference_path(s)
                .context("reference repository unavailable for branch creation")?;
            replay.borrow_objects_from_path(&reference_path.join("objects"))?;
            replay
                .run(&["update-ref", "refs/heads/source", &source_head])
                .await?;
            (source_head.clone(), replay, "refs/heads/source".to_string())
        } else {
            if !work.has_commit(&source_view).await {
                let refspec = format!("+refs/heads/_{source_head}:refs/heads/base");
                work.run(&[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-write-fetch-head",
                    &git_url(&s.pinned_url(&source_head, &source_filter)),
                    &refspec,
                ])
                .await?;
            }
            let mut list = vec![
                "rev-list",
                "--reverse",
                "--topo-order",
                "--parents",
                cmd.new.as_str(),
            ];
            let not_base = format!("^{source_view}");
            list.push(&not_base);
            let listing = work.run(&list).await?;
            let mut commits = Vec::new();
            for line in listing.lines() {
                let mut fields = line.split_whitespace();
                let id = fields.next().context("empty creation history")?;
                let parents: Vec<_> = fields.collect();
                if parents.len() != 1 {
                    return refusal(if parents.len() > 1 {
                        Code::Merge
                    } else {
                        Code::Branch
                    });
                }
                commits.push((id.to_string(), parents[0].to_string()));
            }
            if commits.first().map(|(_, p)| p.as_str()) != Some(source_view.as_str()) {
                return refusal(Code::FastForward);
            }
            let mut pushed = Vec::with_capacity(commits.len());
            for (id, parent) in &commits {
                pushed.push(PushCommit {
                    id: id.clone(),
                    changes: work.changes(Some(parent), id).await?,
                });
            }
            let upstream_paths = self
                .gw
                .policy
                .all_paths_at(s, &source_head)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let rights = self
                .gw
                .policy
                .rights_files_at(s, &source_head)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let ctx = PushContext {
                user: &source_user,
                base: &acl,
                base_rights: &rights,
                upstream_paths: &upstream_paths,
                max_file_bytes: self.gw.cfg.max_file_bytes,
            };
            let refusals = check_push(&ctx, &pushed);
            if !refusals.is_empty() {
                return Ok(Verdict::Refused(refusals));
            }
            let replay = Work::new(&self.gw.cfg.state_dir, upstream_secret(s)).await?;
            replay.borrow_objects_of(&work)?;
            if let Some(path) = self.gw.policy.reference_path(s) {
                replay.borrow_objects_from_path(&path.join("objects"))?;
            }
            let target = replay.replay_on(&source_head, &pushed).await?;
            (target, replay, String::new())
        };
        let direct_upstream = if self.managed_reference() {
            Some(
                self.gw
                    .reference_git
                    .as_ref()
                    .context("managed reference service unavailable")?
                    .upstream_repo_url(&s.tenant)
                    .context("real upstream URL unavailable")?,
            )
        } else {
            self.gw.policy.upstream_url(s)
        };
        let direct_write = direct_upstream.is_some();
        let write_upstream = git_url(direct_upstream.as_deref().unwrap_or(&s.repo_url()));
        let lease = force_with_lease(branch, "");
        let target_ref = if source_ref.is_empty() {
            format!("{target}:refs/heads/{branch}")
        } else {
            format!("{source_ref}:refs/heads/{branch}")
        };
        let push_args = [
            "push",
            "--porcelain",
            "--no-verify",
            &lease,
            &write_upstream,
            &target_ref,
        ];
        if !write_starting() {
            return std::future::pending().await;
        }
        let write = match if direct_write {
            push_work
                .output_with_auth(&push_args, upstream_secret(s))
                .await
        } else {
            push_work.output(&push_args).await
        } {
            Ok(o) => WriteCall::new(
                direct_write,
                o.status.success(),
                &String::from_utf8_lossy(&o.stdout),
                &String::from_utf8_lossy(&o.stderr),
                branch,
            ),
            Err(_) => WriteCall::failed(),
        };
        let deadline = Instant::now() + READ_BACK_BUDGET;
        let mut refusal_missing_reads = 0u32;
        loop {
            if let Ok(after) = self.gw.policy.branches_only(s).await {
                let got = after.heads.get(branch).cloned();
                let descendant = match got.as_deref() {
                    Some(got) if got != target => {
                        if !push_work.has_commit(got).await {
                            let refspec = format!("+refs/heads/{branch}:refs/heads/readback");
                            let _ = push_work
                                .fetch_ref_direct(
                                    &write_upstream,
                                    &refspec,
                                    direct_write,
                                    upstream_secret(s),
                                )
                                .await;
                        }
                        push_work
                            .is_bounded_descendant(&target, got)
                            .await
                            .unwrap_or(false)
                    }
                    _ => false,
                };
                if got.as_deref() == Some(target.as_str()) || descendant {
                    if let Ok(synced) = self.gw.policy.branches(s).await {
                        self.remember_branches(s, synced);
                    }
                    evict_refused_token(
                        &write,
                        PushOutcome::Accepted,
                        &s.tenant.id,
                        &s.tenant.repo,
                        || self.gw.tenants.upstream_denied(&s.tenant),
                    )
                    .await;
                    return Ok(Verdict::Accepted {
                        head: source_head,
                        new: cmd.new.clone(),
                        note: None,
                    });
                }
                if !write.ok && write.refusal.is_some() {
                    if write.lease_conflict && got.is_some() {
                        break;
                    }
                    if got.is_none() {
                        refusal_missing_reads += 1;
                        if refusal_missing_reads >= REFUSAL_READS {
                            break;
                        }
                    } else {
                        refusal_missing_reads = 0;
                    }
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(if refusal_missing_reads > 0 {
                REFUSAL_READ_GAP
            } else {
                Duration::from_millis(250)
            })
            .await;
        }
        let outcome = if write.ok {
            PushOutcome::Unknown
        } else if write.refusal.is_some() {
            PushOutcome::Refused {
                head_moved: write.lease_conflict,
            }
        } else {
            PushOutcome::Unknown
        };
        evict_refused_token(&write, outcome, &s.tenant.id, &s.tenant.repo, || {
            self.gw.tenants.upstream_denied(&s.tenant)
        })
        .await;
        if !write.ok {
            if let Some(reason) = write.refusal.as_deref() {
                let failure = classify_upstream_failure(reason, write.lease_conflict);
                let code = if failure == UpstreamFailure::Conflict {
                    Code::FastForward
                } else {
                    Code::Upstream
                };
                return Ok(Verdict::Refused(vec![if code == Code::FastForward {
                    Refusal::new(cmd.name.clone(), Code::FastForward)
                } else {
                    Refusal::with(cmd.name.clone(), code, failure.explanation())
                }]));
            }
        }
        Ok(Verdict::Unknown)
    }

    /// After an accepted push: the identity's view of the written commit C (`tip`) should be
    /// the client's commit. A mismatch no longer turns a written push into a refusal (#83): it
    /// is logged and the client gets a fixed warning. If the view cannot be computed, only a
    /// log line.
    async fn view_check(
        &self,
        s: &RepoSession,
        user: &str,
        tip: &str,
        new: &str,
        branch: &str,
    ) -> Option<&'static str> {
        let view = match self.filter_at_branch(s, user, tip, branch).await {
            Ok(Some(f)) => self
                .pinned_advertisement_for_branch(s, user, tip, &f, branch)
                .await
                .ok(),
            Err(_) => None,
            Ok(None) => None,
        };
        match view {
            None => {
                tracing::warn!(identity = %log_id(&user), tenant = %s.tenant.id, tip = %log_id(&tip), "view of the written commit not computable after an accepted push");
                None
            }
            Some(a) if a.tip.as_deref() == Some(new) => None,
            Some(_) => {
                tracing::error!(
                    identity = %log_id(&user), tenant = %s.tenant.id, tip = %log_id(&tip), commit = %log_id(&new),
                    "ALERT: push written but the identity's view of the written commit is not the pushed commit"
                );
                Some(VIEW_DIFFERS)
            }
        }
    }
}

/// Ensures `g` is readable from `work` before evaluating commit ancestry: prefers the fast
/// non-blocking `try_sync_head` into the shared reference repository, and falls back to a
/// direct fetch into the push's isolated replay repository when a concurrent reader holds the
/// reference fetch lock so read-back never waits behind `GITACL_RULES_FAIL_SECS`.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
async fn relate_read_back_tip<P: PolicyStore + 'static>(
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
) -> Result<Observed> {
    relate_read_back_tip_mode(
        work,
        policy,
        s,
        g,
        head,
        tip,
        write_upstream,
        direct_write,
        fetch_refspec,
        sync_cause,
        false,
        true,
    )
    .await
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
fn upstream_secret(s: &RepoSession) -> Option<Secret> {
    s.upstream.authorization.clone().map(Secret::new)
}

fn josh_secret<T, I, P, J>(app: &App<T, I, P, J>, s: &RepoSession) -> Option<Secret>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    J: JoshRuntime + 'static,
{
    app.josh_authorization(s).map(Secret::new)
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
            .and_then(|reference| command_branch(reference))
            .map_or_else(|| OUTCOME_UNKNOWN.to_string(), outcome_unknown)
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

    fn unknown_for(branch: &str) -> Self {
        Finished::Report {
            messages: vec![outcome_unknown(branch)],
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
/// the local `git push` to josh-proxy, which may still complete the write upstream, and leave
/// no trace of what happened. The shutdown drain waits for it within `GITACL_DRAIN_SECS`. The
/// choice between the two is one compare-and-swap on the task's state (see [`PENDING`]).
struct PushTask {
    handle: tokio::task::JoinHandle<Finished>,
    state: Arc<std::sync::atomic::AtomicU8>,
    tenant: String,
}

impl PushTask {
    fn spawn_in<F>(tenant: &str, fut: F) -> Self
    where
        F: Future<Output = Finished> + Send + 'static,
    {
        let state = Arc::new(std::sync::atomic::AtomicU8::new(PENDING));
        let st = Arc::clone(&state);
        let tenant = tenant.to_string();
        let t = tenant.clone();
        let handle = tokio::spawn(PUSH_TASK.scope(Arc::clone(&state), async move {
            // A panic is caught here, inside the task, so that its fixed line is written even
            // when nobody awaits the result any more (response dropped during the write). Its
            // future, and the push permit it holds, are dropped with `CatchPanic`. The panic's
            // message never reaches the logs (only the process's panic hook prints it).
            let done = match CatchPanic(Box::pin(fut)).await {
                Ok(d) => d,
                Err(_) => {
                    tracing::error!(tenant = %t, "push processing task failed: outcome unknown");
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
                    tenant = %t,
                    outcome = done.label(),
                    "push finished after its response was dropped"
                );
            }
            done
        }));
        PushTask {
            handle,
            state,
            tenant,
        }
    }

    #[cfg(test)]
    fn spawn<F>(fut: F) -> Self
    where
        F: Future<Output = Finished> + Send + 'static,
    {
        Self::spawn_in("t1", fut)
    }
}

/// `fut`'s output, or the payload of the panic that polling it raised (the panic itself is
/// reported by the process's panic hook, as for any other task). The future is not polled again
/// after a panic.
struct CatchPanic<F>(Pin<Box<F>>);

impl<F: Future> Future for CatchPanic<F> {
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
                tenant = %self.tenant,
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
const TOO_MANY_QUEUED: &str = "git-acl: too many pushes queued: retry in 30 s";

/// Refusal to retry later: `status` with `Retry-After: <secs>`.
fn retry_later(status: StatusCode, msg: &str, secs: u64) -> Response<Body> {
    let mut r = text(status, msg);
    r.headers_mut().insert(header::RETRY_AFTER, secs.into());
    r
}

/// Log-safe summary of an upstream write refusal: only the "response status" lines added by
/// josh, without the upstream response body (free-form, potentially sensitive text).
#[cfg(test)]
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
        tracing::info!(identity = %log_id(&user), "push refused: compressed pre-flight request");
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
            tracing::info!(identity = %log_id(&user), "push refused: not a pre-flight request");
            unreadable()
        }
        Err(BodyError::TooBig) => {
            tracing::info!(identity = %log_id(&user), "push refused: body longer than its pre-flight declaration");
            unreadable()
        }
        Err(BodyError::Io(_e)) => {
            tracing::info!(identity = %log_id(&user), "pre-flight request interrupted: request body error");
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

fn codes(r: &[Refusal]) -> String {
    let mut c: Vec<&str> = r.iter().map(|r| r.code.as_str()).collect();
    c.dedup();
    format!("{} reason(s): {}", r.len(), c.join(", "))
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
    if branch.is_empty()
        || branch == "@"
        || branch.len() > MAX_BRANCH_NAME_BYTES
        || branch.starts_with('-')
    {
        return None;
    }
    if branch.contains("..") || branch.contains("@{") || branch.ends_with('.') {
        return None;
    }
    if branch.bytes().any(|b| {
        b.is_ascii_control() || matches!(b, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
    }) {
        return None;
    }
    let components = branch.split('/');
    if components.clone().any(|part| {
        part.is_empty()
            || part == "."
            || part == ".."
            || part.starts_with('.')
            || part.ends_with(".lock")
    }) {
        return None;
    }
    if branch.starts_with('/') || branch.ends_with('/') {
        return None;
    }
    Some(branch)
}

fn invalid_branch_ref(name: &str) -> Refusal {
    Refusal::with(
        name,
        Code::Branch,
        "only valid refs/heads/<branch> names are accepted",
    )
}

enum Verdict {
    /// Written: the upstream tip is the replayed commit. `note`: fixed warning for the client.
    Accepted {
        head: String,
        new: String,
        note: Option<&'static str>,
    },
    Refused(Vec<Refusal>),
    /// A write was attempted and the upstream tip could not confirm or rule it out (#83).
    Unknown,
    Http(Response<Body>),
}

#[derive(Clone)]
struct CreationSource {
    branch: String,
    head: String,
    filter: String,
    view: String,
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

/// What the write call to josh returned (#83).
struct WriteCall {
    /// Exit status of `git push`.
    ok: bool,
    /// The upstream's explicit refusal of the branch ([`upstream_refusal`]): its reason.
    refusal: Option<String>,
    /// Full error output: debug logs and token eviction only, never a proof or a client line.
    stderr: String,
    /// Git rejected the exact `--force-with-lease` before Josh wrote upstream.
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

/// A direct upstream push has no josh sideband. Accept only Git's porcelain status for the
/// requested branch, never free-form stderr, as proof of an explicit upstream refusal.
fn direct_refusal(stdout: &str, branch: &str) -> Option<String> {
    let full = format!("refs/heads/{branch}");
    stdout.lines().find_map(|line| {
        let mut fields = line.split('\t');
        if fields.next() != Some("!") {
            return None;
        }
        let refs = fields.next()?;
        let destination = refs.rsplit_once(':').map_or(refs, |(_, dst)| dst);
        if destination != full && destination != branch {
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

/// The upstream's explicit refusal of `branch`, as relayed by josh (#83), or `None`. Two
/// status lines are required, a keyword elsewhere in the output never counts:
/// - ours: the `--porcelain` status of `refs/heads/<branch>` on stdout is a rejection (`!`);
/// - the upstream's: josh pushes to the upstream with its own `git push` and relays that
///   command's output on the sideband, so the upstream's status for the branch arrives as
///   `remote:  ! [rejected] <src> -> <branch> (<reason>)` or `[remote rejected]`, with a
///   single `remote:` prefix (lines the upstream itself sends arrive as `remote: remote:`).
///
/// Returns that line's reason. Josh answers `(hook declined)` on our status line for every
/// failure, including its own failures after the upstream applied the write (answer lost,
/// josh stopped): without the upstream's status line, no proof.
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
        // Josh prefixes the upstream line once. A line without this prefix is not proof that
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

/// Whether Git rejected the exact expected-old-oid lease before the remote write. Josh emits the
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

/// A rewrite (force push) by a repository admin whose view isn't the whole tree.
const REWRITE_NEEDS_FULL_VIEW: &str =
    "rewriting history needs a view of the whole repository; push the change as a new commit";

fn force_with_lease(branch: &str, head: &str) -> String {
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
            tenant, write_ok = write.ok, answered, ?seen,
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
    tenant: &str,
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
        tenant,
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
    tenant: &str,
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
                            tracing::warn!(tenant, "ancestry check failed");
                            tracing::debug!(tenant, "ancestry check: git error");
                            Observed::Unknown
                        }
                        Err(_) => {
                            tracing::warn!(tenant, "ancestry check timed out");
                            Observed::Unknown
                        }
                    }
                };
                last_tip = Some(g);
                observed
            }
            Ok(Err(_e)) => {
                tracing::warn!(tenant, "tip unreadable after write");
                tracing::debug!(tenant, "tip read-back: git error");
                Observed::Unknown
            }
            Err(_) => {
                tracing::warn!(tenant, "tip read-back timed out");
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
                tracing::warn!(tenant, after_known = last_tip.is_some(), "upstream tip unreadable or not related to the replayed commit within the budget");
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
/// for other requests; josh decodes them.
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
struct Work {
    dir: PathBuf,
    upstream_auth: Option<Secret>,
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Work {
    async fn new(state_dir: &Path, upstream_auth: Option<Secret>) -> Result<Self> {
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
        let work = Work { dir, upstream_auth };
        work.run(&["init", "--bare", "--quiet"]).await?;
        Ok(work)
    }

    /// Isolated `git` (gitcmd): cleared environment, no global/system config, service
    /// credentials via environment, never in arguments.
    fn git(&self) -> Command {
        gitcmd::git_command(&self.dir, self.upstream_auth.as_ref())
    }

    async fn run(&self, args: &[&str]) -> Result<String> {
        let out = gitcmd::run(self.git().args(args), Input::None).await?;
        String::from_utf8(out).context("non-UTF-8 git output")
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
    async fn output_with_auth(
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

    async fn run_bytes(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        gitcmd::run(self.git().args(args), Input::Bytes(input)).await
    }

    /// `git` using the temporary replay index.
    async fn run_index(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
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

    /// Replays pushed commits onto `head`'s full tree: each commit keeps its headers
    /// (author, dates, message…) and gets its replayed parent's tree modified only by its own
    /// changes; the first commit has `head` as its sole parent. Deletions run first (a file
    /// replaced by a directory or vice versa); a file colliding with an existing directory
    /// (or vice versa) fails replay instead of overwriting content from H. Returns the final
    /// commit SHA.
    async fn replay_on(&self, head: &str, pushed: &[PushCommit]) -> Result<String> {
        self.run_index(&["read-tree", head], b"")
            .await
            .context("reading H tree")?;
        let listing = self.run_index(&["ls-files", "-z"], b"").await?;
        let mut tree = PathSet::default();
        for path in listing.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            tree.insert(&String::from_utf8_lossy(path));
        }
        let mut parent = head.to_string();
        for c in pushed {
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
            let object = rewrite_commit(&raw, &tree, &parent)?;
            let id = self
                .run_bytes(&["hash-object", "-t", "commit", "-w", "--stdin"], &object)
                .await?;
            parent = String::from_utf8(id)?.trim().to_string();
        }
        Ok(parent)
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

    #[cfg(test)]
    async fn commit_date(&self, id: &str) -> Result<i64> {
        self.run(&["log", "-1", "--format=%ct", id])
            .await?
            .trim()
            .parse::<i64>()
            .map_err(|_| anyhow::anyhow!("unreadable committer date"))
    }

    /// Relates the upstream tip `g` to the written commit `tip` (C) and the base `base` (H),
    /// in the replay repo (unfiltered: never the identity's repo, SEC-03) (#83). Fetches `g`
    /// from josh (`url` pinned at `g`) cut at H's committer date (`--shallow-since`), C and H
    /// offered as known commits: a tip just above H costs only the newer commits (josh ignores
    /// `--filter`, and git refuses `--depth` together with `--shallow-since`). Proofs only:
    /// more than [`ANCESTRY_MAX_COMMITS`] commits between H and `g` → `Unknown`; C reachable
    /// from `g` → `Descendant`; H reachable from `g` with the whole history between them
    /// fetched (no shallow boundary) and without C → `Moved`; anything else (older than H,
    /// unrelated, a branch forked below H, or cut by a wrong or non-monotonic date) →
    /// `Unknown`. A cut only hides history, so a wrong date can only yield `Unknown`. The
    /// caller bounds the time.
    #[cfg(test)]
    async fn relate(&self, url: &str, g: &str, base: &str, tip: &str) -> Result<Observed> {
        self.relate_within(url, g, base, tip, ANCESTRY_MAX_BYTES)
            .await
    }

    /// [`Self::relate`] with the size bound of the download as a parameter (tests).
    #[cfg(test)]
    async fn relate_within(
        &self,
        url: &str,
        g: &str,
        base: &str,
        tip: &str,
        max_bytes: u64,
    ) -> Result<Observed> {
        let refspec = format!("+refs/heads/_{g}:refs/heads/after");
        self.relate_with_refspec(url, g, base, tip, max_bytes, &refspec)
            .await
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

    #[cfg(test)]
    async fn relate_with_refspec(
        &self,
        url: &str,
        g: &str,
        base: &str,
        tip: &str,
        max_bytes: u64,
        refspec: &str,
    ) -> Result<Observed> {
        self.run(&["update-ref", "refs/heads/replayed", tip])
            .await?;
        let base_date = self.commit_date(base).await?;
        let tip_date = self.commit_date(tip).await?;
        let merge = match self.output(&["merge-base", base, tip]).await {
            Ok(out) if out.status.success() => {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            }
            _ => self
                .run(&["rev-parse", &format!("{tip}^")])
                .await
                .unwrap_or_else(|_| tip.to_string()),
        };
        let merge_date = self.commit_date(&merge).await?;
        let since = format!(
            "--shallow-since={}",
            base_date.min(tip_date).min(merge_date)
        );
        let mut cmd = self.git();
        cmd.args([
            "-c",
            "fetch.unpackLimit=1",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            &since,
            url,
            refspec,
        ]);
        let limit = max_bytes as libc::rlim_t;
        // SAFETY: only setrlimit, async-signal-safe, between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                let fsize = libc::rlimit {
                    rlim_cur: limit,
                    rlim_max: limit,
                };
                let core = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &fsize) != 0
                    || libc::setrlimit(libc::RLIMIT_CORE, &core) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let out = gitcmd::output(&mut cmd, Input::None).await?;
        if !out.status.success() {
            // Size bound exceeded (git stopped by SIGXFSZ) or fetch error: drop the partial
            // pack, the outcome is unknown for the caller.
            self.remove_partial_packs();
            bail!(
                "ancestry fetch failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let got = self.run(&["rev-parse", "refs/heads/after"]).await?;
        if got.trim() != g {
            bail!("fetched tip differs from the tip read back");
        }
        let above = self.run(&["rev-list", g, &format!("^{base}")]).await?;
        if above.lines().count() > ANCESTRY_MAX_COMMITS {
            return Ok(Observed::Unknown);
        }
        if self.is_ancestor(tip, g).await? {
            return Ok(Observed::Descendant);
        }
        if !self.is_ancestor(base, g).await? {
            return Ok(Observed::Unknown);
        }
        let shallow = std::fs::read_to_string(self.dir.join("shallow")).unwrap_or_default();
        let cut: std::collections::HashSet<&str> = shallow.lines().collect();
        if above.lines().any(|c| cut.contains(c)) {
            return Ok(Observed::Unknown);
        }
        Ok(Observed::Moved)
    }

    /// Removes temporary pack files left by an interrupted fetch.
    #[cfg(test)]
    fn remove_partial_packs(&self) {
        let pack = self.dir.join("objects").join("pack");
        if let Ok(entries) = std::fs::read_dir(&pack) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with("tmp_") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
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
        Ok(count <= ANCESTRY_MAX_COMMITS)
    }

    /// Changes in `commit` relative to `parent` (or the empty tree).
    async fn changes(&self, parent: Option<&str>, commit: &str) -> Result<Vec<Change>> {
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
            let old = self.entry(d.old_mode, &d.old_oid, &sizes, None).await?;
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
                if needs_text(path) && mode != MODE_GITLINK && size <= MAX_RIGHTS_FILE_BYTES =>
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

/// Commit object `raw` with a different tree and a single parent; everything else (author,
/// dates, message, other headers) unchanged.
fn rewrite_commit(raw: &[u8], tree: &str, parent: &str) -> Result<Vec<u8>> {
    let mut rest = raw;
    loop {
        let end = rest
            .iter()
            .position(|b| *b == b'\n')
            .context("truncated commit object")?;
        let line = &rest[..end];
        if line.starts_with(b"tree ") || line.starts_with(b"parent ") {
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    let mut out = format!("tree {tree}\nparent {parent}\n").into_bytes();
    out.extend_from_slice(rest);
    Ok(out)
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
                Finished::unknown_for("main"),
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
        let (_, unknown) = Finished::unknown_for("main").streamed(&outcome);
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
            Finished::unknown_for("main")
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
            l.contains("push response dropped after the upstream write started: processing continues to its outcome")
                && l.contains("tenant=t1"),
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
                        && l.contains("tenant=t1")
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
            failed.contains("ERROR") && failed.contains("tenant=t1"),
            "{failed}"
        );
        let end = l
            .lines()
            .find(|x| x.contains("push finished after its response was dropped"))
            .unwrap_or_else(|| panic!("{l}"));
        assert!(
            end.contains("tenant=t1") && end.contains("outcome=\"unknown\""),
            "{end}"
        );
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
                                    Finished::unknown_for("main")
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

    // Real output of `git push --porcelain` to josh-proxy r26.08.28 (load suite stack, git 2.50),
    // trailing sideband padding included. Our status line, identical in every failure:
    const OUT_REJECTED: &str = "To http://josh:8000/private/depot.git@86d78ece6300aa11713fad52a25c3d67d71d7c55:/.git\n!\t06fa8db73ba27584c06578336216caa9d0ad7e4f:refs/heads/main\t[remote rejected] (hook declined)\nDone\n";
    const OUT_OK: &str = "To http://josh:8000/private/depot.git@59939870d77794360107b25e441ceb2734bd60ea:/.git\n*\t224c8f027fd3def9fbc98cabe873fb1dde50733f:refs/heads/main\t[new branch]\nDone\n";
    const ERR_OK: &str = "remote: josh-proxy: pre-receive hook        \nremote: upstream: response status: 200 OK        \nremote: upstream: response body:        \nremote: \nremote: To http://upstream-relay:8080/private/depot.git        \nremote:    5993987..224c8f0  JOSH_PUSH -> main        \n";
    /// The upstream moved since H: its own status line, relayed by josh.
    const ERR_CONFLICT: &str = "remote: josh-proxy: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: To http://upstream-relay:8080/private/depot.git        \nremote:  ! [rejected]        JOSH_PUSH -> main (non-fast-forward)        \nremote: error: failed to push some refs to 'http://upstream-relay:8080/private/depot.git'        \nremote: hint: Updates were rejected because a pushed branch tip is behind its remote        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://josh:8000/private/depot.git@224c8f027fd3def9fbc98cabe873fb1dde50733f:/.git'\n";
    /// An upstream hook refused, its message carrying a conflict keyword (`remote: remote:`).
    const ERR_HOOK: &str = "remote: josh-proxy: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: remote: protected branch: cannot lock ref refs/heads/main                \nremote: To http://upstream-relay:8080/private/depot.git        \nremote:  ! [remote rejected] JOSH_PUSH -> main (pre-receive hook declined)        \nremote: error: failed to push some refs to 'http://upstream-relay:8080/private/depot.git'        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://josh:8000/private/depot.git@86d78ece6300aa11713fad52a25c3d67d71d7c55:/.git'\n";
    /// F1: the upstream applied the write, its answer was lost on the way back to josh.
    const ERR_DROPPED: &str = "remote: josh-proxy: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: error: RPC failed; curl 52 Empty reply from server        \nremote: send-pack: unexpected disconnect while reading sideband packet        \nremote: fatal: the remote end hung up unexpectedly        \nremote: Everything up-to-date        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://josh:8000/private/depot.git@86d78ece6300aa11713fad52a25c3d67d71d7c55:/.git'\n";
    /// Josh failing on a step of its own after the write, with a conflict keyword.
    const ERR_JOSH_LOCK: &str = "remote: josh-proxy: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: error: cannot lock ref 'refs/josh/upstream/main': is at 1 but expected 2        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs\n";

    /// Service token refused by the upstream on the write (HTTP 403 relayed by josh, measured
    /// on the load suite stack), plus a free-form line as GitHub sends it.
    const ERR_TOKEN: &str = "remote: josh-proxy: pre-receive hook        \nremote: upstream: response status: 500 Internal Server Error        \nremote: upstream: response body:        \nremote: \nremote: remote: Permission to acme/SECRET-NAME.git denied to bot.        \nremote: fatal: unable to access 'http://upstream-relay:8080/private/depot.git/': The requested URL returned error: 403        \nremote: error: hook declined to update refs/heads/main        \nerror: failed to push some refs to 'http://josh:8000/private/depot.git@588b6ec653374c1c7ed1080df17f5b096127d45a:/.git'\n";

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
        assert_eq!(r(OUT_REJECTED, ERR_JOSH_LOCK), None);
        // Josh refusing our credentials: no ref status at all.
        assert_eq!(
            r(
                "",
                "fatal: Authentication failed for 'http://josh:8000/x.git/'\n"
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
                "remote:  ! [rejected]        JOSH_PUSH -> dev (fetch first)\n"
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

    /// #91: Josh's receive-pack rejects a stale exact lease locally, so there is no upstream
    /// status line to relay. That status is still conclusive and must never become "unknown",
    /// including when the branch was rolled back below the commit on which rights were checked.
    #[tokio::test]
    async fn stale_lease_is_a_conclusive_upstream_conflict() {
        assert_eq!(
            force_with_lease("main", "0123456789012345678901234567890123456789"),
            "--force-with-lease=refs/heads/main:0123456789012345678901234567890123456789"
        );
        let out = "To http://josh/private/depot.git\n\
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
        let out = "To http://josh/private/depot.git\n\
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
            Box::pin(async move { next.map(str::to_string).context("josh unreachable") })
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
        for err in [ERR_JOSH_LOCK, ERR_DROPPED] {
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
        // A single read of H (josh gone right after): never a refusal.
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
            l.contains("ALERT: push outcome unknown") && l.contains("tenant=\"t1\""),
            "{l}"
        );
        assert!(l.contains("write_ok=true"), "{l}");
        // Write reported ok, main moved without C: unknown, with an alert.
        reset_logs(&buf);
        let (c, _, _) = concluded(ok(), vec![Some(OTHER)], Some(Observed::Moved), budget).await;
        assert_eq!((c.outcome, c.seen), (PushOutcome::Unknown, Observed::Moved));
        assert!(logs(&buf).contains("ALERT: push outcome unknown"));
        // Read-back warnings carry the workspace and no free-form text.
        reset_logs(&buf);
        let _ = concluded(ok(), vec![], None, Duration::from_millis(300)).await;
        let l = logs(&buf);
        assert!(
            l.contains("WARN") && l.contains("tip unreadable after write"),
            "{l}"
        );
        let warns: Vec<&str> = l.lines().filter(|x| x.contains(" WARN ")).collect();
        assert!(
            !warns.is_empty() && warns.iter().all(|x| x.contains("tenant=\"t1\"")),
            "{l}"
        );
    }

    #[tokio::test]
    async fn read_back_loop_sequences() {
        let budget = Duration::from_millis(1500);
        let slack = Duration::from_millis(400);
        // B: H read once, then josh gone: unknown (not "refused"), last tip kept for logs.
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
    #[tokio::test]
    async fn relate_upstream_tip() {
        let state = std::env::temp_dir().join(format!("git-acl-rel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::fs::create_dir_all(&state).unwrap();
        let up = state.join("up.git");
        let git = |dir: &Path, args: &[&str]| {
            let o = std::process::Command::new("git")
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                o.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        git(&state, &["init", "-q", "--bare", up.to_str().unwrap()]);
        // Distinct trees so that each commit carries its own objects; `date`: committer date.
        let commit = |parents: &[&str], msg: &str, date: u64| {
            let pipe = |args: &[&str], input: String| {
                let o = std::process::Command::new("git")
                    .current_dir(&up)
                    .args(args)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .and_then(|mut c| {
                        use std::io::Write;
                        c.stdin.take().unwrap().write_all(input.as_bytes())?;
                        c.wait_with_output()
                    })
                    .unwrap();
                String::from_utf8(o.stdout).unwrap().trim().to_string()
            };
            // "BIG…": about 400 KB of incompressible text, for the size bound.
            let content = if msg.starts_with("BIG") {
                let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
                (0..50_000)
                    .map(|_| {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        format!("{x:016x}")
                    })
                    .collect::<String>()
            } else {
                msg.repeat(200)
            };
            let blob = pipe(&["hash-object", "-w", "--stdin"], content);
            let tree = pipe(&["mktree"], format!("100644 blob {blob}\tf-{msg}\n"));
            let mut a = vec!["commit-tree", tree.as_str(), "-m", msg];
            for p in parents {
                a.extend(["-p", p]);
            }
            let stamp = format!("{} +0000", 1_700_000_000 + date);
            let o = std::process::Command::new("git")
                .current_dir(&up)
                .args(&a)
                .env("GIT_AUTHOR_NAME", "A")
                .env("GIT_AUTHOR_EMAIL", "a@x")
                .env("GIT_COMMITTER_NAME", "A")
                .env("GIT_COMMITTER_EMAIL", "a@x")
                .env("GIT_AUTHOR_DATE", &stamp)
                .env("GIT_COMMITTER_DATE", &stamp)
                .output()
                .unwrap();
            assert!(o.status.success());
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        // 150 commits below H, dates increasing.
        let mut below = commit(&[], "B0", 1_000);
        let h0 = below.clone();
        for i in 1..150 {
            below = commit(&[&below], &format!("B{i}"), 1_000 + i);
        }
        let h = commit(&[&below], "H", 2_000);
        let c = commit(&[&h], "C", 3_000);
        let d = commit(&[&c], "D", 4_000);
        let e = commit(&[&h], "E", 3_500);
        let mut far = h.clone();
        for i in 0..110 {
            far = commit(&[&far], &format!("F{i}"), 5_000 + i);
        }
        // Merge of a branch forked below H (dates after H).
        let fork = commit(&[&h0], "K", 2_500);
        let merge = commit(&[&e, &fork], "M", 6_000);
        // Unrelated history.
        let u0 = commit(&[], "U0", 2_500);
        let u1 = commit(&[&u0], "U1", 2_600);
        // Wrong, non-monotonic dates: above H, and above C.
        let w1 = commit(&[&h], "W1", 500);
        let w2 = commit(&[&w1], "W2", 2_600);
        let x1 = commit(&[&c], "X1", 100);
        let x2 = commit(&[&x1], "X2", 4_100);
        let big = commit(&[&h], "BIG", 3_600);
        for x in [&h, &h0, &d, &e, &far, &merge, &u1, &w2, &x2, &big] {
            git(&up, &["update-ref", &format!("refs/heads/_{x}"), x]);
        }
        let port = serve_git(state.clone()).await;
        let url = format!("http://127.0.0.1:{port}/up.git");
        // Replay repo as after step 9: H shallow (depth 1), and C.
        let work = Work::new(&state, None).await.unwrap();
        let h_ref = format!("+refs/heads/_{h}:refs/heads/upstream");
        work.run(&["fetch", "--quiet", "--no-tags", "--depth=1", &url, &h_ref])
            .await
            .unwrap();
        let c_ref = format!("+refs/heads/_{d}:refs/heads/tmp");
        work.run(&["fetch", "--quiet", "--no-tags", "--depth=2", &url, &c_ref])
            .await
            .unwrap();
        work.run(&["update-ref", "-d", "refs/heads/tmp"])
            .await
            .unwrap();
        let rel = |g: String| {
            let (w, u, h, c) = (&work, url.clone(), h.clone(), c.clone());
            // An error is "unknown" for the caller (logged, fixed text).
            async move { w.relate(&u, &g, &h, &c).await.unwrap_or(Observed::Unknown) }
        };
        let objects = || async { work.run(&["count-objects", "-v"]).await.unwrap() };
        let before = objects().await;
        assert_eq!(rel(e.clone()).await, Observed::Moved);
        // G = H + 1 over 150 commits below H: nothing below H fetched (cut at H's date).
        let fetched = work
            .run(&["rev-list", "--count", "refs/heads/after"])
            .await
            .unwrap();
        assert_eq!(fetched.trim(), "2", "E and H only; before: {before}");
        assert_eq!(rel(d.clone()).await, Observed::Descendant);
        // D: older than H, never "moved".
        assert_eq!(rel(h0.clone()).await, Observed::Unknown);
        // E: more than 100 commits above H.
        assert_eq!(rel(far.clone()).await, Observed::Unknown);
        // Merge of a branch forked below H: cut, unknown.
        assert_eq!(rel(merge.clone()).await, Observed::Unknown);
        // Unrelated history: unknown.
        assert_eq!(rel(u1.clone()).await, Observed::Unknown);
        // Wrong dates only hide history: unknown, never "moved" nor "accepted" by mistake.
        assert_eq!(rel(w2.clone()).await, Observed::Unknown);
        assert_eq!(rel(x2.clone()).await, Observed::Unknown);
        // The reference-repository path performs the same proof from already synchronized local
        // objects, with no fetch or shallow-since option.
        assert_eq!(
            work.relate_direct(&d, &h, &c).await.unwrap(),
            Observed::Descendant
        );
        assert_eq!(
            work.relate_direct(&e, &h, &c).await.unwrap(),
            Observed::Moved
        );
        assert_eq!(
            work.relate_direct(&h, &h, &c).await.unwrap(),
            Observed::Base
        );
        // Synchronize the remaining candidate tips once. `relate_direct` itself must only use
        // these local objects and its bounded rev-list walk.
        for (name, oid) in [("rollback", &h0), ("fork", &merge), ("far", &far)] {
            let refspec = format!("+refs/heads/_{oid}:refs/heads/{name}");
            work.run(&["fetch", "--quiet", "--no-tags", &url, &refspec])
                .await
                .unwrap();
        }
        assert_eq!(
            work.relate_direct(&h0, &h, &c).await.unwrap(),
            Observed::Unknown
        );
        assert_eq!(
            work.relate_direct(&merge, &h, &c).await.unwrap(),
            Observed::Unknown
        );
        assert_eq!(
            work.relate_direct(&far, &h, &c).await.unwrap(),
            Observed::Unknown
        );
        // The whole chain with the real check: write failed (answer lost), main moved without
        // C → refused "main changed"; write reported ok, same tip → unknown.
        for (write, want) in [
            (
                WriteCall::new(false, false, OUT_REJECTED, ERR_DROPPED, "main"),
                PushOutcome::Refused { head_moved: true },
            ),
            (
                WriteCall::new(false, true, OUT_OK, ERR_OK, "main"),
                PushOutcome::Unknown,
            ),
        ] {
            let g = e.clone();
            let read = move || {
                let g = g.clone();
                async move { Ok(g) }
            };
            let relate = |g: String| {
                let (w, u, h, c) = (&work, url.clone(), h.clone(), c.clone());
                async move { w.relate(&u, &g, &h, &c).await }
            };
            let done = conclude(&write, read, relate, &h, &c, "t1", Duration::from_secs(10)).await;
            assert_eq!(done.outcome, want);
        }
        // Size bound: a download beyond it stops git; error (unknown for the caller), no
        // partial pack left, no git process left; the same tip within the bound is related.
        let small = 64 * 1024;
        let err = work
            .relate_within(&url, &big, &h, &c, small)
            .await
            .unwrap_err();
        // index-pack, the process writing the pack, is the one stopped.
        assert!(format!("{err:#}").contains("index-pack"), "{err:#}");
        let leftovers: Vec<String> = walk(&work.dir)
            .into_iter()
            .filter(|p| p.contains("/objects/pack/tmp_"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let port_s = format!("127.0.0.1:{port}");
        // `ps -A -o args=` (macOS, procps), `ps -o args` (busybox, in the image).
        let ps = std::process::Command::new("ps")
            .args(["-A", "-o", "args="])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .unwrap_or_else(|| {
                std::process::Command::new("ps")
                    .args(["-o", "args"])
                    .output()
                    .unwrap()
            });
        let ps = String::from_utf8_lossy(&ps.stdout);
        assert!(
            !ps.lines()
                .any(|l| l.contains(&port_s) && !l.contains("ps -A")),
            "git process left: {ps}"
        );
        assert_eq!(
            work.relate_within(&url, &big, &h, &c, ANCESTRY_MAX_BYTES)
                .await
                .unwrap(),
            Observed::Moved
        );
        // josh unreachable: error, hence unknown for the caller.
        let gone = format!("http://127.0.0.1:{port}/missing.git");
        assert!(work.relate(&gone, &d, &h, &c).await.is_err());
        drop(work);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn command_branch_matches_single_head_ref_rules() {
        for branch in ["main", "feature/topic", "x.y", "x-y", "x_1"] {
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

    /// Every file path under `dir`.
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

    #[tokio::test]
    async fn captured_push_logs_exclude_identity_and_upstream_paths() {
        let (buf, _guard) = capture_logs();
        tracing::info!(identity = %log_id("identity@example.test"), "push refused");
        let failed = WriteCall::new(
            false,
            false,
            OUT_REJECTED,
            "remote: denied /srv/hidden-folder/secret.txt",
            "main",
        );
        let _ = concluded(
            failed,
            vec![Some(BASE), Some(BASE)],
            None,
            Duration::from_millis(20),
        )
        .await;
        let output = logs(&buf);
        assert!(
            !output.contains("/srv/hidden-folder/secret.txt"),
            "{output}"
        );
        assert!(!output.contains("remote: denied"), "{output}");
        assert!(!output.contains("identity@example.test"), "{output}");
    }

    #[test]
    fn upstream_body_is_not_logged() {
        let err = "git push --quiet failed: remote: josh-proxy: pre-receive hook\n\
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
        let out = rewrite_commit(raw, "tttt", "pppp").unwrap();
        assert_eq!(
            out,
            b"tree tttt\nparent pppp\nauthor A <a@x> 1 +0000\ncommitter C <c@x> 2 +0100\n\nmessage\n\nbody\n"
        );
        let root = b"tree aaaa\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n";
        assert_eq!(
            rewrite_commit(root, "t", "p").unwrap(),
            b"tree t\nparent p\nauthor A <a@x> 1 +0000\ncommitter A <a@x> 1 +0000\n\nm\n"
        );
        assert!(rewrite_commit(b"tree a", "t", "p").is_err());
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
        assert!(parse_raw_diff(b"").unwrap().is_empty());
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
        let (secret, notes, new_notes, extra) = (
            blob("secret").await,
            blob("notes").await,
            blob("notes v2").await,
            blob("new").await,
        );
        // H: a hidden folder (rh/direction/) and a visible file.
        let index =
            format!("100644 {secret}\trh/direction/grille.md\0100644 {notes}\tdev/notes.md\0");
        work.run_index(
            &["update-index", "-z", "--add", "--index-info"],
            index.as_bytes(),
        )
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
        let tip = work.replay_on(&head, &pushed).await.unwrap();
        let parent = work.run(&["rev-parse", &format!("{tip}^")]).await.unwrap();
        assert_eq!(parent.trim(), head);
        let files = work
            .run(&["ls-tree", "-r", "--name-only", &tip])
            .await
            .unwrap();
        assert_eq!(files, "dev/a.md\ndev/notes.md\nrh/direction/grille.md\n");
        let msg = work
            .run(&["log", "-1", "--format=%an|%s", &tip])
            .await
            .unwrap();
        assert_eq!(msg.trim(), "A|push");
        // A file replacing the hidden folder: replay fails, nothing is overwritten.
        let collide = vec![PushCommit {
            id: pushed_c,
            changes: vec![change("rh/direction", entry(&extra))],
        }];
        assert!(work.replay_on(&head, &collide).await.is_err());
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

    #[tokio::test]
    async fn relate_read_back_fetches_direct_when_try_sync_head_is_contended() {
        use gitacl_core::{JoshLease, UpstreamAccess, JOSH_HARDENED};
        use gitacl_reference_repository::{ReferenceGitService, ReferenceRepository};
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

        struct ContendedSyncPolicy {
            try_calls: AtomicUsize,
        }

        impl PolicyStore for ContendedSyncPolicy {
            async fn head(&self, _s: &RepoSession) -> Result<String> {
                unreachable!("head not used in relate_read_back_tip")
            }

            async fn rules_files(
                &self,
                _s: &RepoSession,
                _head: &str,
            ) -> Result<(String, Vec<(String, String)>)> {
                unreachable!("rules_files not used in relate_read_back_tip")
            }

            async fn try_sync_head(
                &self,
                _s: &RepoSession,
                _remote_head: &str,
                _cause: &'static str,
            ) -> Result<Option<String>> {
                self.try_calls.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(None)
            }
        }

        fn git(dir: &Path, args: &[&str]) -> String {
            let output = std::process::Command::new("git")
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "git-acl-relate-contended-{}-{nanos}",
            std::process::id()
        ));
        let source = root.join("source");
        let upstream_root = root.join("upstream-ref");
        let gateway_root = root.join("gateway-ref");
        let work_root = root.join("work");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&work_root).unwrap();
        git(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        std::fs::write(source.join("file.txt"), "base\n").unwrap();
        git(&source, &["add", "-A"]);
        git(&source, &["commit", "-qm", "H"]);
        let h0 = git(&source, &["rev-parse", "HEAD"]);

        let upstream_repo = upstream_root.join("upstream/org/repo.git");
        std::fs::create_dir_all(upstream_repo.parent().unwrap()).unwrap();
        git(
            &root,
            &[
                "clone",
                "--bare",
                source.to_str().unwrap(),
                upstream_repo.to_str().unwrap(),
            ],
        );

        let upstream_ref = Arc::new(
            ReferenceRepository::new(
                upstream_root,
                TenantContext {
                    id: "upstream".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let service = ReferenceGitService::bind(0).await.unwrap();
        let auth = service.register(upstream_ref);
        let upstream_url = format!("{}/org/repo.git", service.base_url());

        let gateway_ref = ReferenceRepository::new(
            gateway_root,
            TenantContext {
                id: "gateway".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        gateway_ref
            .fetch_if_needed(&upstream_url, Some(&auth), &h0, "action")
            .await
            .unwrap();

        let work = Work::new(&work_root, Some(Secret::new(auth.clone())))
            .await
            .unwrap();
        work.borrow_objects_from_path(&gateway_ref.path().join("objects"))
            .unwrap();
        work.run(&["update-ref", "refs/heads/upstream", &h0])
            .await
            .unwrap();

        // Build replayed commit `tip` (`C`) on top of `h0` inside `work`.
        let blob_c = String::from_utf8(
            work.run_bytes(&["hash-object", "-w", "--stdin"], b"replayed\n")
                .await
                .unwrap(),
        )
        .unwrap()
        .trim()
        .to_string();
        let tip = work
            .replay_on(
                &h0,
                &[PushCommit {
                    id: h0.clone(),
                    changes: vec![Change {
                        path: "dev.txt".into(),
                        old: None,
                        new: Some(Entry {
                            mode: 0o100644,
                            oid: blob_c,
                            size: 9,
                            text: None,
                        }),
                    }],
                }],
            )
            .await
            .unwrap();

        // Copy `tip` into upstream and create `desc` on top of `tip` and `moved` on top of `h0`
        // directly in `upstream_repo` (neither exists in `work` or `gateway_ref`).
        git(
            &upstream_repo,
            &[
                "fetch",
                "--quiet",
                work.dir.to_str().unwrap(),
                &format!("{tip}:refs/heads/tmp-c"),
            ],
        );
        let tip_tree = git(&upstream_repo, &["rev-parse", &format!("{tip}^{{tree}}")]);
        let desc = git(
            &upstream_repo,
            &["commit-tree", &tip_tree, "-p", &tip, "-m", "descendant"],
        );
        git(&upstream_repo, &["update-ref", "refs/heads/main", &desc]);

        let h0_tree = git(&upstream_repo, &["rev-parse", &format!("{h0}^{{tree}}")]);
        let moved = git(
            &upstream_repo,
            &["commit-tree", &h0_tree, "-p", &h0, "-m", "moved"],
        );

        let policy = AclStore::with_source(ContendedSyncPolicy {
            try_calls: AtomicUsize::new(0),
        });
        let session = RepoSession {
            tenant: TenantContext {
                id: "gateway".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess {
                authorization: Some(auth),
            },
            josh: JoshLease::new(
                "http://127.0.0.1:0".into(),
                Arc::new(std::sync::atomic::AtomicU8::new(JOSH_HARDENED)),
            ),
        };

        assert!(!work.has_commit(&desc).await);
        let observed_desc = relate_read_back_tip(
            &work,
            &policy,
            &session,
            &desc,
            &h0,
            &tip,
            &upstream_url,
            true,
            "+refs/heads/main:refs/heads/after",
            "push",
        )
        .await
        .unwrap();
        assert_eq!(observed_desc, Observed::Descendant);
        assert_eq!(policy.source().try_calls.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(gateway_ref.read_head().await.unwrap(), h0);

        git(&upstream_repo, &["update-ref", "refs/heads/main", &moved]);
        assert!(!work.has_commit(&moved).await);
        let observed_moved = relate_read_back_tip(
            &work,
            &policy,
            &session,
            &moved,
            &h0,
            &tip,
            &upstream_url,
            true,
            "+refs/heads/main:refs/heads/after",
            "refusal",
        )
        .await
        .unwrap();
        assert_eq!(observed_moved, Observed::Moved);
        assert_eq!(policy.source().try_calls.load(AtomicOrdering::SeqCst), 2);
        assert_eq!(gateway_ref.read_head().await.unwrap(), h0);

        drop(work);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn admit_push_and_may_write_follow_last_branches_invalidation() {
        use crate::proxy::ACCESS_DENIED;
        use crate::{App, Gateway, GatewayConfig, StaticJosh};
        use gitacl_core::{
            IdentityProvider, JoshLease, MaintenanceConfig, PackMaintenance,
            ProtectedResourceMetadata, RequestTarget, Resolution, TenantError, TenantResolver,
            UpstreamAccess, Verdict, JOSH_HARDENED,
        };
        use gitacl_reference_repository::{BranchSnapshot, ReferenceConfig};
        use std::collections::BTreeMap;

        const H3: &str = "3333333333333333333333333333333333333333";
        const HBAD: &str = "4444444444444444444444444444444444444444";

        struct DummyTenants;
        impl TenantResolver for DummyTenants {
            fn name(&self) -> &'static str {
                "dummy"
            }
            async fn resolve(
                &self,
                _target: &RequestTarget<'_>,
                _identity: &AuthenticatedIdentity,
            ) -> std::result::Result<Resolution, TenantError> {
                Err(TenantError::Unknown)
            }
            async fn upstream_denied(&self, _tenant: &TenantContext) {}
            async fn probe(&self) -> std::result::Result<Option<Resolution>, TenantError> {
                Ok(None)
            }
        }

        struct DummyIdentity;
        impl IdentityProvider for DummyIdentity {
            fn name(&self) -> &'static str {
                "dummy"
            }
            async fn identify(&self, user: &str, _secret: &str) -> Verdict {
                Verdict::Person(AuthenticatedIdentity {
                    person: user.into(),
                    external_subject: format!("sub-{user}"),
                    issuer: None,
                    email: None,
                    machine: false,
                })
            }
            async fn is_ready(&self) -> bool {
                true
            }
            fn discovery(&self, _origin: &str) -> Option<ProtectedResourceMetadata> {
                None
            }
        }

        struct BranchRulesPolicy;
        impl PolicyStore for BranchRulesPolicy {
            async fn head(&self, _s: &RepoSession) -> Result<String> {
                Ok(BASE.into())
            }
            async fn rules_files(
                &self,
                _s: &RepoSession,
                head: &str,
            ) -> Result<(String, Vec<(String, String)>)> {
                match head {
                    BASE => Ok((
                        "t1".into(),
                        vec![
                            (
                                ".org/users.yaml".into(),
                                "version: 2\nusers:\n  alice:\n    email: alice@acme.test\n".into(),
                            ),
                            (
                                ".permissions".into(),
                                "version: 2\ngrants:\n  alice: read\n".into(),
                            ),
                        ],
                    )),
                    TIP => Ok((
                        "t2".into(),
                        vec![
                            (
                                ".org/users.yaml".into(),
                                "version: 2\nusers:\n  alice:\n    email: alice@acme.test\n  bob:\n    email: bob@acme.test\n".into(),
                            ),
                            (
                                ".permissions".into(),
                                "version: 2\ngrants:\n  alice: write\n  bob: read\n".into(),
                            ),
                        ],
                    )),
                    HBAD => Ok((
                        "tb".into(),
                        vec![
                            (
                                ".org/users.yaml".into(),
                                "version: 2\nusers:\n  alice:\n    email: alice@acme.test\n".into(),
                            ),
                            (".permissions".into(), "version: 2\nnope: 1\n".into()),
                        ],
                    )),
                    _ => bail!("head {head} must stay uncached"),
                }
            }
        }

        let app = Arc::new(App::new(Gateway {
            cfg: GatewayConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                state_dir: PathBuf::from("/nonexistent"),
                public_url: None,
                max_file_bytes: crate::DEFAULT_MAX_FILE_BYTES,
                max_push_bytes: crate::DEFAULT_MAX_PUSH_BYTES,
                limits: crate::LimitsConfig::default(),
                reference: ReferenceConfig::default(),
                drain_secs: crate::config::DEFAULT_DRAIN_SECS,
                push_keepalive_secs: crate::config::DEFAULT_PUSH_KEEPALIVE_SECS,
            },
            tenants: DummyTenants,
            identity: DummyIdentity,
            policy: AclStore::with_source(BranchRulesPolicy),
            josh: StaticJosh::new(
                "http://127.0.0.1:0".into(),
                None,
                PackMaintenance::new(MaintenanceConfig::default()),
            ),
            http: reqwest::Client::new(),
            telemetry: crate::Telemetry::disabled(),
            reference_git: None,
        }));

        let tenant = TenantContext {
            id: "ws".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        };
        let session = RepoSession {
            tenant: tenant.clone(),
            upstream: UpstreamAccess::default(),
            josh: JoshLease::new(
                "http://127.0.0.1:0".into(),
                Arc::new(std::sync::atomic::AtomicU8::new(JOSH_HARDENED)),
            ),
        };
        let bob = AuthenticatedIdentity {
            person: "bob".into(),
            external_subject: "sub-bob".into(),
            issuer: Some("https://iss.test".into()),
            email: Some("bob@acme.test".into()),
            machine: false,
        };
        let alice = AuthenticatedIdentity {
            person: "alice".into(),
            external_subject: "alice".into(),
            issuer: None,
            email: None,
            machine: false,
        };

        // Populate cache for BASE (main) and TIP (feat); keep H3 uncached.
        app.gw.policy.rules_at(&session, BASE).await.unwrap();
        app.gw.policy.rules_at(&session, TIP).await.unwrap();

        let headers = HeaderMap::new();

        // 1. Branch added with uncached head: fail-open on both admission and pre-body cap.
        app.remember_branches(
            &session,
            BranchSnapshot {
                heads: BTreeMap::from([("main".into(), BASE.into()), ("feat".into(), H3.into())]),
            },
        );
        assert!(app.admit_push(&tenant, &bob, &headers, true).is_ok());
        assert!(app.may_write_somewhere(&session, &alice).await.unwrap());

        // 2. Multi-branch snapshot all cached where feat grants bob membership and alice write.
        app.remember_branches(
            &session,
            BranchSnapshot {
                heads: BTreeMap::from([("main".into(), BASE.into()), ("feat".into(), TIP.into())]),
            },
        );
        assert!(app.admit_push(&tenant, &bob, &headers, true).is_ok());
        assert!(app.may_write_somewhere(&session, &alice).await.unwrap());

        // 3. Branch deletion drops feat immediately without waiting for any TTL.
        app.remember_branches(
            &session,
            BranchSnapshot {
                heads: BTreeMap::from([("main".into(), BASE.into())]),
            },
        );
        let Err(denied) = app.admit_push(&tenant, &bob, &headers, true) else {
            panic!("expected 403 ACCESS_DENIED after branch deletion");
        };
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let denied_body = axum::body::to_bytes(denied.into_body(), 1 << 20)
            .await
            .unwrap();
        assert_eq!(
            std::str::from_utf8(&denied_body).unwrap().trim_end(),
            ACCESS_DENIED
        );
        assert!(!app.may_write_somewhere(&session, &alice).await.unwrap());

        // 4. Default branch rules are always loaded/checked even with uncached extra branches,
        // and deterministically invalid cached branches do not trigger fail-open.
        app.remember_branches(
            &session,
            BranchSnapshot {
                heads: BTreeMap::from([("main".into(), HBAD.into()), ("feat".into(), H3.into())]),
            },
        );
        let err = app.may_write_somewhere(&session, &alice).await.unwrap_err();
        assert_eq!(err.status(), StatusCode::SERVICE_UNAVAILABLE);

        // `HBAD` is now deterministically cached as `RulesError::Invalid`: it is not a valid
        // rules cache entry, so pre-body admission stays fail-open.
        app.remember_branches(
            &session,
            BranchSnapshot {
                heads: BTreeMap::from([("main".into(), BASE.into()), ("feat".into(), HBAD.into())]),
            },
        );
        assert!(app.may_write_somewhere(&session, &alice).await.unwrap());
    }
}
