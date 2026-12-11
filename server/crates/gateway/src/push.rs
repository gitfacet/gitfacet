//! Push handling: full validation by the gateway, then upstream write through josh.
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
//!    first parent H), then pushed to josh via its unfiltered URL pinned at H, service
//!    credentials passed via environment, never any push option. Upstream only accepts a
//!    fast-forward: if `main` moved since H, nothing is written. (Pushing into the filtered
//!    view would cause josh to attach the commit to the oldest upstream commit with the same
//!    view, breaking every push after a commit invisible to the identity.)
//! 10. after any write attempt (succeeded, failed, or interrupted), read the upstream tip G
//!     back, uncached, with retries, 10 s in all (#83). G is the written commit C or descends
//!     from it (bounded ancestry check in the replay repo) → accepted; a view of C that differs
//!     from the client's commit only adds a warning. The write failed and G is past H without
//!     C, or G is H with an explicit upstream answer → `upstream` (never josh's or upstream's
//!     raw message), with an explanation chosen by `acl::push_policy::classify_upstream_failure`
//!     (#23): conflict, service-token permissions, upstream rule, or unknown cause. Anything
//!     else (G unreadable or not related within the bounds, a failed write without answer, C
//!     missing after a write reported ok) → failed status with the fixed line "push outcome
//!     unknown", never a refusal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use acl::push_policy::{
    check_push, classify_upstream_failure, needs_text, render_refusals, Change, Code, Entry,
    PushCommit, PushContext, Refusal, UpstreamFailure, MAX_RIGHTS_FILE_BYTES, MODE_GITLINK,
};
use anyhow::{bail, Context, Result};
use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use gitacl_core::gitcmd::{self, Input};
use gitacl_core::{
    mask_credentials, private_dir, IdentityProvider, JoshRuntime, PolicyStore, RepoSession, Secret,
    TenantResolver,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::pktline;
use crate::proxy::{bad_gateway, no_store, text, App};

/// Identity josh filter: the upstream repository as-is.
const UNFILTERED: &str = ":/";
const ZERO_ID: &str = "0000000000000000000000000000000000000000";
/// Slack for ref commands beyond the maximum packfile size.
const COMMANDS_SLACK: usize = 1 << 20;
/// `ng` reason displayed by git (`! [remote rejected] main -> main (…)`).
const NG_REASON: &str = "denied by git-acl";
/// `ng` reason when the outcome of a write is unknown: never worded as a refusal (#83).
const UNKNOWN_REASON: &str = "push outcome unknown";
/// Line sent when the upstream tip can neither confirm nor rule out the write (#83).
const OUTCOME_UNKNOWN: &str =
    "git-acl: push outcome unknown: run git fetch to check whether your commit is on main";
/// Warning sent with an accepted push whose view of the written commit is not the client's commit.
const VIEW_DIFFERS: &str = "git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run git pull --rebase before your next push";
/// Total time spent reading the upstream tip back after a write attempt (#83).
const READ_BACK_BUDGET: Duration = Duration::from_secs(10);
const READ_BACK_FIRST_DELAY: Duration = Duration::from_millis(250);
const READ_BACK_MAX_DELAY: Duration = Duration::from_secs(2);
/// Commits fetched at most from a newer upstream tip to relate it to the written commit (#83):
/// bounds the volume of the ancestry check; beyond it, the outcome is unknown.
const ANCESTRY_DEPTH: &str = "100";

impl<T, I, P, J> App<T, I, P, J>
where
    T: TenantResolver,
    I: IdentityProvider,
    P: PolicyStore,
    J: JoshRuntime,
{
    /// `GET info/refs?service=git-receive-pack`.
    pub(crate) async fn receive_advertise(&self, s: &RepoSession, user: &str) -> Response<Body> {
        let head = match self.current_head(s).await {
            Ok(h) => h,
            Err(r) => return r,
        };
        let filter = match self.filter_at(s, user, &head).await {
            Ok(f) => f,
            Err(r) => return r,
        };
        let adv = match self.pinned_advertisement(s, user, &head, &filter).await {
            Ok(a) => a,
            Err(r) => return r,
        };
        tracing::info!(%user, tenant = %s.tenant.id, %head, rest = %"info/refs", "push: advertise");
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-receive-pack-advertisement",
                )
                .body(Body::from(pktline::build_receive_advertisement(
                    &s.tenant.branch,
                    adv.tip.as_deref(),
                )))
                .unwrap(),
        )
    }

    /// `POST git-receive-pack`.
    pub(crate) async fn receive(
        &self,
        s: &RepoSession,
        user: &str,
        req: Request<Body>,
    ) -> Response<Body> {
        let app = self;
        let branch_ref = format!("refs/heads/{}", s.tenant.branch);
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
            tracing::info!(%user, "push too large (declared Content-Length)");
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
        // (b) Write permission at H, before reading the body.
        let head = match app.current_head(s).await {
            Ok(h) => h,
            Err(r) => return r,
        };
        let may_write = match app.gw.policy.rules_at(s, &head).await {
            Ok(acl) => acl.may_write_somewhere(user),
            Err(e) => return app.rules_failure(s, user, &e).await,
        };
        // (c) Processing permit, non-blocking.
        let Some(_permit) = app.limits.try_push() else {
            tracing::info!(%user, "push refused: too many concurrent pushes");
            let mut r = text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl: too many pushes in progress, try again",
            );
            r.headers_mut()
                .insert(header::RETRY_AFTER, "5".parse().unwrap());
            return r;
        };
        let work = match Work::new(&app.gw.cfg.state_dir, upstream_secret(s)).await {
            Ok(w) => w,
            Err(e) => {
                tracing::error!(%user, "push failed: {e:#}");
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
        match read_body_to_file(body, &raw_path, cap).await {
            Ok(()) => {}
            Err(BodyError::TooBig) if !may_write => {
                tracing::info!(%user, "push refused: no write permission (body not read)");
                return refuse_no_write(&branch_ref);
            }
            Err(BodyError::TooBig) => {
                tracing::info!(%user, "push too large");
                return too_big(&branch_ref);
            }
            Err(BodyError::Io(e)) => {
                tracing::info!(%user, "push interrupted: {e}");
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
                Ok(Err(BodyError::Io(e))) => {
                    tracing::info!(%user, "unreadable push: {e}");
                    return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
                }
                Err(e) => {
                    tracing::error!(%user, "decompression failed: {e}");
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
            Err(e) => {
                tracing::error!(%user, "push body unreadable: {e}");
                return bad_gateway();
            }
        };
        let head_bytes = match read_head(&plain_path, COMMANDS_SLACK) {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(%user, "push body unreadable: {e}");
                return bad_gateway();
            }
        };
        if head_bytes.as_slice() == b"0000" && total == 4 {
            // Git pre-flight probe before a large push ("0000" body): checks access only.
            return no_store(
                Response::builder()
                    .status(StatusCode::OK)
                    .header(
                        header::CONTENT_TYPE,
                        "application/x-git-receive-pack-result",
                    )
                    .body(Body::empty())
                    .unwrap(),
            );
        }
        let request = match pktline::parse_receive_request(&head_bytes) {
            Ok(r) => r,
            Err(e) => {
                tracing::info!(%user, "unreadable push: {e}");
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

        // 1. Commands.
        let mut refusals = Vec::new();
        for c in &request.commands {
            if request.push_options || c.name != branch_ref || c.is_delete() {
                refusals.push(Refusal::new(c.name.clone(), Code::Branch));
            }
        }
        if request.shallow && refusals.is_empty() {
            refusals.push(Refusal::new(branch_ref.clone(), Code::FastForward));
        }
        if !refusals.is_empty() {
            tracing::info!(%user, "push refused: {}", codes(&refusals));
            return outcome.respond(&refusals);
        }
        let command = request.commands[0].clone();
        if request.commands.len() != 1 {
            // Two commands targeting the same ref.
            return outcome.respond(&[Refusal::new(branch_ref, Code::Branch)]);
        }
        // Per-workspace and per-identity rate limit (SEC-10, SEC-15), checked before git work.
        if !app
            .limits
            .allow_push(&format!("{}\u{0}{user}", s.tenant.id))
        {
            tracing::info!(%user, "push refused: rate limit");
            return outcome.respond(&[Refusal::with(branch_ref, Code::RateLimit, TOO_MANY)]);
        }

        match app.run_push(s, user, &command, work, &pack).await {
            Ok(Verdict::Accepted { head, new, note }) => {
                tracing::info!(%user, tenant = %s.tenant.id, base = %head, commit = %new, "push accepted");
                let notes: Vec<String> = note.iter().map(|n| n.to_string()).collect();
                outcome.reply(&notes, Ok(()))
            }
            Ok(Verdict::Unknown) => {
                tracing::warn!(%user, tenant = %s.tenant.id, "push outcome unknown");
                outcome.reply(&[OUTCOME_UNKNOWN.to_string()], Err(UNKNOWN_REASON))
            }
            Ok(Verdict::Refused(r)) => {
                tracing::info!(%user, "push refused: {}", codes(&r));
                outcome.respond(&r)
            }
            Ok(Verdict::Http(resp)) => resp,
            Err(e) => {
                tracing::error!(%user, "push failed: {e:#}");
                bad_gateway()
            }
        }
    }

    async fn run_push(
        &self,
        s: &RepoSession,
        user: &str,
        cmd: &pktline::RefCommand,
        work: Work,
        pack: &PackFile,
    ) -> Result<Verdict> {
        let app = self;
        let branch_ref = cmd.name.clone();
        let refuse = |code: Code| {
            Ok(Verdict::Refused(vec![Refusal::new(
                branch_ref.clone(),
                code,
            )]))
        };

        // 2. Base commit H, rules, view, upstream paths, permission files.
        let head = match app.current_head(s).await {
            Ok(h) => h,
            Err(r) => return Ok(Verdict::Http(r)),
        };
        let acl = match app.gw.policy.rules_at(s, &head).await {
            Ok(a) => a,
            Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
        };
        let filter = match app.filter_at(s, user, &head).await {
            Ok(f) => f,
            Err(r) => return Ok(Verdict::Http(r)),
        };
        let upstream_paths = match app.gw.policy.all_paths_at(s, &head).await {
            Ok(p) => p,
            Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
        };
        let base_rights = match app.gw.policy.rights_files_at(s, &head).await {
            Ok(f) => f,
            Err(e) => return Ok(Verdict::Http(app.rules_failure(s, user, &e).await)),
        };

        // 3. Temporary repo (created before reading body): identity's view and pushed objects
        // only, never unfiltered H.
        let pinned = git_url(&s.pinned_url(&head, &filter));

        // 4. Identity's view at H.
        let adv = match app.pinned_advertisement(s, user, &head, &filter).await {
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
            if let Err(e) = work.index_pack(pack, app.gw.cfg.max_push_bytes).await {
                tracing::info!(%user, "pack rejected: {e:#}");
                return bad_pack();
            }
        }
        if work.object_type(&cmd.new).await.as_deref() != Some("commit") {
            return refuse(Code::FastForward);
        }
        if !work.is_complete(&cmd.new, base.as_deref()).await? {
            tracing::info!(%user, "pack rejected: missing objects");
            return bad_pack();
        }

        // 7. Ancestry and linear history.
        if let Some(v) = &base {
            if !work.is_ancestor(v, &cmd.new).await? {
                return refuse(Code::FastForward);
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
        if let Some(v) = &base {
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
                0 if base.is_none() && i == 0 => commits.push((id, None)),
                _ => return refuse(Code::Merge),
            }
        }
        if commits.is_empty() {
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
            user,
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
        let replay = Work::new(&app.gw.cfg.state_dir, upstream_secret(s)).await?;
        replay.borrow_objects_of(&work)?;
        // Keep the first repo alive: the second borrows its objects.
        let _first = work;
        let work = replay;
        let upstream = git_url(&s.pinned_url(&head, UNFILTERED));
        let refspec = format!("+refs/heads/_{head}:refs/heads/upstream");
        work.run(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--depth=1",
            &upstream,
            &refspec,
        ])
        .await
        .context("fetching H")?;
        let tip = work.replay_on(&head, &pushed).await?;
        let target = format!("{tip}:refs/heads/{}", s.tenant.branch);
        // Full stderr (classification #23), never sent to the client. A failed or interrupted
        // call (timeout, josh gone) is a write attempt too: the upstream may have applied it.
        let (write_ok, stderr) = match work
            .output(&["push", "--quiet", "--no-verify", &upstream, &target])
            .await
        {
            Ok(o) => (
                o.status.success(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            ),
            Err(e) => {
                tracing::warn!(%user, tenant = %s.tenant.id, %head, "write call to josh failed: {e:#}");
                (false, String::new())
            }
        };
        if !write_ok && !stderr.is_empty() {
            // At info level, only HTTP status codes reported by josh: the upstream response body
            // is free-form text (T-FUITE-04, SEC-25).
            tracing::warn!(%user, tenant = %s.tenant.id, %head, "write rejected by josh: {}", upstream_summary(&stderr));
        }

        // 10. The upstream decides (#83): read its tip back, whatever the write call returned.
        let failure = classify_upstream_failure(&stderr, false);
        let answered = !write_ok && failure != UpstreamFailure::Unknown;
        let (seen, after) = app
            .read_back(s, &work, &head, &tip, write_ok, answered)
            .await;
        let after = after.as_deref().unwrap_or("unreadable");
        match decide_outcome(write_ok, answered, seen) {
            PushOutcome::Accepted => {
                if !write_ok {
                    tracing::warn!(
                        %user, tenant = %s.tenant.id, base = %head, %tip, %after,
                        "write call failed but the upstream tip contains the replayed commit: push accepted"
                    );
                }
                if seen == Observed::Descendant {
                    tracing::info!(%user, tenant = %s.tenant.id, %tip, %after, "replayed commit already below a newer upstream tip");
                }
                let note = app.view_check(s, user, &tip, &cmd.new).await;
                Ok(Verdict::Accepted {
                    head,
                    new: cmd.new.clone(),
                    note,
                })
            }
            PushOutcome::Unknown => {
                tracing::error!(
                    %user, tenant = %s.tenant.id, base = %head, %tip, %after, write_ok, ?seen,
                    "ALERT: push outcome unknown: upstream tip unreadable, ancestry not checkable, or written commit missing after a successful write"
                );
                Ok(Verdict::Unknown)
            }
            PushOutcome::Refused { head_moved } => {
                // Write failure: classified cause (#23), single fixed line for the client.
                let failure = if head_moved {
                    UpstreamFailure::Conflict
                } else {
                    failure
                };
                let cause = failure.cause();
                match failure {
                    UpstreamFailure::Denied => {
                        tracing::error!(
                            %user, tenant = %s.tenant.id, repo = %s.tenant.repo, cause,
                            "ALERT upstream configuration: service token cannot write to upstream repository"
                        );
                        app.gw.tenants.upstream_denied(&s.tenant).await;
                    }
                    _ => tracing::warn!(
                        %user, tenant = %s.tenant.id, repo = %s.tenant.repo, cause,
                        "write rejected by upstream"
                    ),
                }
                tracing::debug!(
                    tenant = %s.tenant.id, cause,
                    "git push output: {}",
                    mask_credentials(&stderr)
                );
                Ok(Verdict::Refused(vec![Refusal::with(
                    branch_ref,
                    Code::Upstream,
                    failure.explanation(),
                )]))
            }
        }
    }

    /// Reads the upstream tip after a write attempt (never cached: every call goes through josh
    /// to the upstream) and relates it to the replayed commit `tip` ([`read_back_loop`]). A
    /// tip that is neither `tip` nor the base is related in the replay repo `work`
    /// ([`Work::relate`], bounded fetch). Returns what was observed last and the last tip read.
    async fn read_back(
        &self,
        s: &RepoSession,
        work: &Work,
        base: &str,
        tip: &str,
        write_ok: bool,
        answered: bool,
    ) -> (Observed, Option<String>) {
        let read = || async {
            self.gw
                .policy
                .head(s)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))
        };
        let relate = |g: String| {
            let url = git_url(&s.pinned_url(&g, UNFILTERED));
            async move { work.relate(&url, &g, base, tip).await }
        };
        let (seen, after) = read_back_loop(
            read,
            relate,
            base,
            tip,
            write_ok,
            answered,
            READ_BACK_BUDGET,
        )
        .await;
        if seen == Observed::Unknown {
            tracing::warn!(tenant = %s.tenant.id, after = after.as_deref().unwrap_or("unreadable"), "upstream tip unreadable or not related to the replayed commit within the budget");
        }
        (seen, after)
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
    ) -> Option<&'static str> {
        let view = match self.filter_at(s, user, tip).await {
            Ok(f) => self.pinned_advertisement(s, user, tip, &f).await.ok(),
            Err(_) => None,
        };
        match view {
            None => {
                tracing::warn!(%user, tenant = %s.tenant.id, %tip, "view of the written commit not computable after an accepted push");
                None
            }
            Some(a) if a.tip.as_deref() == Some(new) => None,
            Some(_) => {
                tracing::error!(
                    %user, tenant = %s.tenant.id, %tip, commit = %new,
                    "ALERT: push written but the identity's view of the written commit is not the pushed commit"
                );
                Some(VIEW_DIFFERS)
            }
        }
    }
}

/// Session upstream access as a secret value (never passed in git CLI arguments).
fn upstream_secret(s: &RepoSession) -> Option<Secret> {
    s.upstream.authorization.clone().map(Secret::new)
}

/// Response for a parsed push: per-ref status report, messages on band 2.
struct Outcome {
    sideband: bool,
    report: bool,
    refs: Vec<String>,
}

impl Outcome {
    fn respond(&self, refusals: &[Refusal]) -> Response<Body> {
        let status = if refusals.is_empty() {
            Ok(())
        } else {
            Err(NG_REASON)
        };
        self.reply(&render_refusals(refusals), status)
    }

    /// Fixed `messages` on band 2 (git prints them after `remote: `), then the same status for
    /// every ref: `ok`, or `ng` with `reason`.
    fn reply(&self, messages: &[String], status: Result<(), &str>) -> Response<Body> {
        let refs: Vec<(String, Result<(), String>)> = self
            .refs
            .iter()
            .map(|r| (r.clone(), status.map_err(str::to_string)))
            .collect();
        let body = pktline::receive_result(self.sideband, self.report, messages, &refs);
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

/// Log-safe summary of an upstream write refusal: only the "response status" lines added by
/// josh, without the upstream response body (free-form, potentially sensitive text).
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

/// Whether an observation settles the outcome, or another read may still change it. G
/// containing C settles; G past H without C settles (a fast-forward on H can no longer land,
/// and after a write reported ok rereading will not help). G still on H settles only for a
/// failed write the upstream explicitly answered (`answered`): after a write reported ok it
/// may be a stale read, after a failed write without an answer the write may still land.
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
/// whole loop never exceeds `budget`. A failed or late read, or relation, resets the
/// observation to unknown: an older observation is kept only for logs (the returned tip).
async fn read_back_loop<R, RF, A, AF>(
    mut read: R,
    mut relate: A,
    base: &str,
    tip: &str,
    write_ok: bool,
    answered: bool,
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
                        Ok(Err(e)) => {
                            // Free-form git and upstream text: debug level only (SEC-25).
                            tracing::warn!("ancestry check failed");
                            tracing::debug!(
                                "ancestry check: {}",
                                mask_credentials(&format!("{e:#}"))
                            );
                            Observed::Unknown
                        }
                        Err(_) => {
                            tracing::warn!("ancestry check timed out");
                            Observed::Unknown
                        }
                    }
                };
                last_tip = Some(g);
                observed
            }
            Ok(Err(e)) => {
                tracing::warn!("tip unreadable after write");
                tracing::debug!("tip read-back: {}", mask_credentials(&format!("{e:#}")));
                Observed::Unknown
            }
            Err(_) => {
                tracing::warn!("tip read-back timed out");
                Observed::Unknown
            }
        };
        if settles(seen, write_ok, answered) {
            return (seen, last_tip);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return (seen, last_tip);
        }
        tokio::time::sleep(delay.min(left)).await;
        delay = (delay * 2).min(READ_BACK_MAX_DELAY);
    }
}

/// URL for the git command line: filter characters that curl rejects in URLs (quotes, angle
/// brackets, spaces…) are percent-encoded as `%XX`, just like the gateway's HTTP client does
/// for other requests; josh decodes them.
fn git_url(url: &str) -> String {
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

    /// Like [`Self::run`], returning exit status and full stderr.
    async fn output(&self, args: &[&str]) -> Result<std::process::Output> {
        gitcmd::output(self.git().args(args), Input::None).await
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
        let objects = other.dir.join("objects");
        let mut line = objects
            .to_str()
            .context("non-UTF-8 temporary repo path")?
            .to_string();
        line.push('\n');
        std::fs::write(self.dir.join("objects/info/alternates"), line)?;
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

    /// Relates the upstream tip `g` to the written commit `tip` (C) and the base `base` (H),
    /// in the replay repo (unfiltered: never the identity's repo, SEC-03) (#83). Fetches `g`
    /// from josh (`url` pinned at `g`) with at most [`ANCESTRY_DEPTH`] commits, C and H offered
    /// as known commits, so a tip that descends from them costs only the newer commits. Proofs
    /// only: C reachable from `g` → `Descendant`; H reachable from `g` with the whole history
    /// between them fetched (no shallow boundary) and without C → `Moved`; anything else
    /// (older than H, deeper than the bound, unrelated) → `Unknown`. The caller bounds the time.
    async fn relate(&self, url: &str, g: &str, base: &str, tip: &str) -> Result<Observed> {
        self.run(&["update-ref", "refs/heads/replayed", tip])
            .await?;
        let refspec = format!("+refs/heads/_{g}:refs/heads/after");
        let depth = format!("--depth={ANCESTRY_DEPTH}");
        self.run(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            &depth,
            url,
            &refspec,
        ])
        .await?;
        let got = self.run(&["rev-parse", "refs/heads/after"]).await?;
        if got.trim() != g {
            bail!("fetched tip differs from the tip read back");
        }
        if self.is_ancestor(tip, g).await? {
            return Ok(Observed::Descendant);
        }
        if !self.is_ancestor(base, g).await? {
            return Ok(Observed::Unknown);
        }
        let above = self.run(&["rev-list", g, &format!("^{base}")]).await?;
        let shallow = std::fs::read_to_string(self.dir.join("shallow")).unwrap_or_default();
        let cut: std::collections::HashSet<&str> = shallow.lines().collect();
        if above.lines().any(|c| cut.contains(c)) {
            return Ok(Observed::Unknown);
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

    /// Scripted read-back: `reads` are returned in order (`None` = read error), then errors;
    /// `relation` answers every ancestry check (`None` = never answers).
    async fn scripted(
        reads: Vec<Option<&'static str>>,
        relation: Option<Observed>,
        write_ok: bool,
        answered: bool,
        budget: Duration,
    ) -> ((Observed, Option<String>), usize, Duration) {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reads = std::sync::Arc::new(reads);
        let (c, r) = (calls.clone(), reads.clone());
        let read = move || {
            let i = c.fetch_add(1, Ordering::SeqCst);
            let next = r.get(i).copied().flatten();
            async move { next.map(str::to_string).context("josh unreachable") }
        };
        let relate = move |_g: String| async move {
            match relation {
                Some(o) => Ok(o),
                None => {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    Ok(Observed::Unknown)
                }
            }
        };
        let t = std::time::Instant::now();
        let out = read_back_loop(read, relate, BASE, TIP, write_ok, answered, budget).await;
        (out, calls.load(Ordering::SeqCst), t.elapsed())
    }

    #[tokio::test]
    async fn read_back_loop_sequences() {
        let budget = Duration::from_millis(1500);
        let slack = Duration::from_millis(400);
        // B: H read once, then josh gone: unknown (not "refused"), last tip kept for logs.
        for write_ok in [true, false] {
            let ((seen, last), n, _) =
                scripted(vec![Some(BASE)], None, write_ok, false, budget).await;
            assert_eq!((seen, last.as_deref()), (Observed::Unknown, Some(BASE)));
            assert!(n >= 2);
            assert_eq!(
                decide_outcome(write_ok, false, seen),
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
        // Same with an explicit upstream answer: one read, refused.
        let ((seen, _), n, _) = scripted(vec![Some(BASE)], None, false, true, budget).await;
        assert_eq!((seen, n), (Observed::Base, 1));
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

    /// The bounded fetch relates G to C and H through a real smart-HTTP server
    /// (`git http-backend`), only with proofs.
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
        // Distinct trees so that each commit carries its own objects.
        let commit = |parent: Option<&str>, msg: &str| {
            let o = std::process::Command::new("git")
                .current_dir(&up)
                .args(["hash-object", "-w", "--stdin"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut c| {
                    use std::io::Write;
                    c.stdin.take().unwrap().write_all(msg.as_bytes())?;
                    c.wait_with_output()
                })
                .unwrap();
            let blob = String::from_utf8(o.stdout).unwrap().trim().to_string();
            let o = std::process::Command::new("git")
                .current_dir(&up)
                .args(["mktree"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut c| {
                    use std::io::Write;
                    c.stdin
                        .take()
                        .unwrap()
                        .write_all(format!("100644 blob {blob}\tf-{msg}\n").as_bytes())?;
                    c.wait_with_output()
                })
                .unwrap();
            let tree = String::from_utf8(o.stdout).unwrap().trim().to_string();
            let mut a = vec!["-c", "user.name=A", "-c", "user.email=a@x"];
            a.extend(["commit-tree", tree.as_str(), "-m", msg]);
            if let Some(p) = parent {
                a.extend(["-p", p]);
            }
            git(&up, &a)
        };
        let h0 = commit(None, "H0");
        let h = commit(Some(&h0), "H");
        let c = commit(Some(&h), "C");
        let d = commit(Some(&c), "D");
        let e = commit(Some(&h), "E");
        let mut far = h.clone();
        for i in 0..110 {
            far = commit(Some(&far), &format!("F{i}"));
        }
        for x in [&h, &h0, &d, &e, &far] {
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
            async move { w.relate(&u, &g, &h, &c).await.unwrap() }
        };
        assert_eq!(rel(d.clone()).await, Observed::Descendant);
        assert_eq!(rel(e.clone()).await, Observed::Moved);
        // D: older than H, never "moved".
        assert_eq!(rel(h0.clone()).await, Observed::Unknown);
        // E: beyond the fetch depth, never "moved".
        assert_eq!(rel(far.clone()).await, Observed::Unknown);
        // josh unreachable: error, hence unknown for the caller.
        let gone = format!("http://127.0.0.1:{port}/missing.git");
        assert!(work.relate(&gone, &d, &h, &c).await.is_err());
        drop(work);
        let _ = std::fs::remove_dir_all(&state);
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
}
