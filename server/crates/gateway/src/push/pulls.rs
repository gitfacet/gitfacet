//! Native pull requests. Only complete upstream tree evidence can authorize a
//! conversation. A diff of projected tips could silently omit a private file.
use super::*;
use crate::proxy::{BranchView, MainPolicySnapshot};
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize, PartialEq)]
struct Evidence {
    base: String,
    head: String,
    target: String,
    // A main ancestry frontier for every changed image survives branch pruning.
    images: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Deserialize)]
struct Comparison {
    source: String,
    target: String,
    #[serde(default)]
    history: Vec<Evidence>,
    #[serde(default)]
    frozen: bool,
    intended: Option<String>,
    strategy: Option<String>,
    expected: Option<Evidence>,
    publish: Option<String>,
}

struct Review<'a> {
    work: &'a Work,
    policy: &'a MainPolicySnapshot,
    views: &'a [BranchView],
    actor: &'a AuthenticatedIdentity,
}

impl Work {
    async fn unique_base(&self, a: &str, b: &str) -> Result<String> {
        let id = self.run(&["merge-base", "--all", a, b]).await?;
        ensure!(is_commit_id(id.trim()), "ambiguous base");
        Ok(id.trim().to_owned())
    }

    async fn delta(&self, old: &str, new: &str) -> Result<Vec<RawDiff>> {
        let bytes = self
            .run_bytes(
                &[
                    "diff-tree",
                    "--raw",
                    "--no-renames",
                    "--no-commit-id",
                    "-r",
                    "-z",
                    old,
                    new,
                ],
                b"",
            )
            .await?;
        let changes = parse_raw_diff(&bytes)?;
        ensure!(changes.len() <= 512, "too many paths");
        Ok(changes)
    }

    async fn range(&self, target: &str, head: &str) -> Result<Vec<Vec<String>>> {
        let lines = self
            .run(&[
                "rev-list",
                "--reverse",
                "--topo-order",
                "--parents",
                "--max-count=129",
                head,
                &format!("^{target}"),
            ])
            .await?;
        let commits: Vec<Vec<_>> = lines
            .lines()
            .map(|line| line.split_whitespace().map(str::to_owned).collect())
            .collect();
        ensure!(
            !commits.is_empty()
                && commits.len() <= 128
                && commits.iter().all(|c| c.len() >= 2 && c.len() <= 9),
            "unsupported range"
        );
        Ok(commits)
    }

    async fn evidence(&self, main: &str, target: &str, head: &str) -> Result<Evidence> {
        let base = self.unique_base(target, head).await?;
        let mut edges = vec![(base.clone(), head.to_owned())];
        for row in self.range(target, head).await? {
            for parent in &row[1..] {
                edges.push((parent.clone(), row[0].clone()));
            }
        }
        let mut versions = BTreeMap::<String, BTreeSet<String>>::new();
        let mut count = 0;
        for (old, new) in edges {
            for entry in self.delta(&old, &new).await? {
                count += 1;
                ensure!(count <= 4096, "change limit");
                if entry.old_mode != 0 {
                    versions
                        .entry(old.clone())
                        .or_default()
                        .insert(entry.path.clone());
                }
                if entry.new_mode != 0 {
                    versions.entry(new.clone()).or_default().insert(entry.path);
                }
            }
        }
        let mut images = BTreeMap::<String, BTreeSet<String>>::new();
        for (commit, paths) in versions {
            let at = self.unique_base(main, &commit).await?;
            images.entry(at).or_default().extend(paths);
        }
        Ok(Evidence {
            base,
            head: head.into(),
            target: target.into(),
            images,
        })
    }

    async fn patch(&self, evidence: &Evidence) -> Result<Vec<Value>> {
        let changes = self.delta(&evidence.base, &evidence.head).await?;
        ensure!(!changes.is_empty(), "empty request");
        let mut result = Vec::new();
        let mut total = 0;
        for entry in changes {
            let path = entry.path;
            if [entry.new_mode, entry.old_mode].contains(&MODE_GITLINK) {
                result.push(json!({"path":path,"diff":"Submodule change"}));
                continue;
            }
            // A stored patch is served to every reader, also after later rights changes: the
            // target may name a file some of them cannot see (ADR-029).
            if [entry.new_mode, entry.old_mode].contains(&MODE_SYMLINK) {
                result.push(json!({"path":path,"diff":"Symbolic link change"}));
                continue;
            }
            // A pathspec also matches what is below it. When a file replaces a folder or the
            // other way round, only this entry has this status.
            let status = match (entry.old_mode, entry.new_mode) {
                (0, _) => "--diff-filter=A",
                (_, 0) => "--diff-filter=D",
                _ => "--diff-filter=MT",
            };
            let ids: Vec<_> = [entry.old_oid.as_str(), entry.new_oid.as_str()]
                .into_iter()
                .filter(|id| *id != ZERO_ID)
                .collect();
            let sizes = self.sizes(&ids).await?;
            let diff = if sizes.values().any(|n| *n > 512 * 1024) {
                "Binary or large file".into()
            } else {
                let bytes = self
                    .run_bytes(
                        &[
                            "--literal-pathspecs",
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-renames",
                            "--no-color",
                            status,
                            &evidence.base,
                            &evidence.head,
                            "--",
                            &path,
                        ],
                        b"",
                    )
                    .await?;
                // Omit index lines containing upstream blob IDs.
                let text = String::from_utf8_lossy(&bytes);
                let mut lines = text
                    .lines()
                    .filter(|s| !s.starts_with("index ") && !s.starts_with("diff --git "));
                lines.by_ref().collect::<Vec<_>>().join("\n")
            };
            total += diff.len();
            ensure!(total <= 2 * 1024 * 1024, "patch too large");
            result.push(json!({"path":path,"diff":diff}));
        }
        Ok(result)
    }
}

impl Review<'_> {
    async fn authorize(&self, e: &Evidence) -> Result<bool> {
        ensure!(!e.images.is_empty(), "missing proof");
        let policy = self.policy;
        let mut writable = true;
        for (at, paths) in &e.images {
            ensure!(
                !paths.is_empty()
                    && is_commit_id(at)
                    && self.work.is_ancestor(at, &policy.main_head).await?,
                "lost history"
            );
            let mut active = None;
            for rule in policy
                .periods
                .as_ref()
                .context("missing periods")?
                .rules
                .iter()
                .rev()
            {
                if let Some(start) = rule.start_main {
                    if !self.work.is_ancestor(&start.to_hex(), at).await? {
                        continue;
                    }
                }
                active = Some(acl::NativePeriodRule {
                    start_main: rule.start_main.map(|s| s.to_hex()),
                    include_dirs: rule.include_dirs.clone(),
                    include_files: rule.include_files.clone(),
                    exclude_paths: rule.exclude_paths.clone(),
                    history_no_splice: rule.history_no_splice,
                });
                break;
            }
            let rule = active.context("no visible period")?;
            for path in paths {
                let role = policy
                    .acl
                    .file_role(&policy.person, path)
                    .context("unreadable")?;
                ensure!(rule.matches_path(path), "history excluded");
                writable &=
                    role >= acl::Role::Write && (!needs_text(path) || role == acl::Role::Admin);
            }
        }
        Ok(writable)
    }

    fn tip(&self, name: &str) -> Result<&str> {
        self.views
            .iter()
            .find(|v| v.branch == name)
            .map(|v| v.head.as_str())
            .context("branch unavailable")
    }

    async fn inspect(&self, item: &Comparison) -> Result<Value> {
        for old in &item.history {
            self.authorize(old).await?;
        }
        if item.frozen {
            ensure!(!item.history.is_empty(), "no evidence");
            let mut merged = false;
            if let Some(id) = &item.intended {
                ensure!(is_commit_id(id), "bad commit");
                let target = self.tip(&item.target)?;
                let base = &item.expected.as_ref().context("missing target")?.target;
                ensure!(is_commit_id(base), "bad target");
                merged = id == target
                    || (self.work.has_commit(id).await
                        && self.work.relate_direct(target, base, id).await?
                            == Observed::Descendant);
            }
            return Ok(json!({"merged":merged}));
        }
        let head = self.tip(&item.source)?;
        let target = self.tip(&item.target)?;
        let e = self
            .work
            .evidence(&self.policy.main_head, target, head)
            .await?;
        let writable = self.authorize(&e).await?;
        let patch = if item.expected.as_ref() == Some(&e) {
            Vec::new()
        } else {
            self.work.patch(&e).await?
        };
        let mut commits = Vec::new();
        let mut commits_truncated = false;
        let range = format!("{}..{head}", self.policy.main_head);
        if let Ok(out) = self
            .work
            .output(&["rev-list", "--max-count=513", &range])
            .await
        {
            if out.status.success() {
                commits = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|sha| is_commit_id(sha))
                    .map(str::to_owned)
                    .collect();
                if commits.len() > 512 {
                    commits.truncate(512);
                    commits_truncated = true;
                }
            }
        }
        Ok(
            json!({"evidence":e,"writable":writable,"patch":patch,"commits":commits,"commits_truncated":commits_truncated}),
        )
    }
}

impl<
        T: TenantResolver + 'static,
        I: IdentityProvider + 'static,
        P: PolicyStore + 'static,
        F: FacetStore + 'static,
    > App<T, I, P, F>
{
    pub(crate) async fn internal_pulls(&self, request: Request<Body>) -> Response<Body> {
        let bytes = match self
            .verify_internal_request(request, "/internal/facet/pulls", 4 * 1024 * 1024)
            .await
        {
            Ok(b) => b,
            Err(r) => return r,
        };
        let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
            return bad_gateway();
        };
        let Ok(items) = serde_json::from_value::<Vec<Comparison>>(body["items"].clone()) else {
            return bad_gateway();
        };
        if items.len() > 64 {
            return bad_gateway();
        }
        let (s, actor) = match self.facet_branches_session(&body).await {
            Ok(v) => v,
            Err(r) => return r,
        };
        let merging = items.iter().any(|i| i.strategy.is_some());
        let _permit = if merging {
            if items.len() != 1 {
                return unavailable();
            }
            let Ok(Some((permit, key))) =
                self.admit_push(&s.tenant, &actor, &HeaderMap::new(), true)
            else {
                return unavailable();
            };
            // Preparation and publication use separate permits but constitute one push.
            if items[0].publish.is_some() && self.limits.allow_push(&key).is_err() {
                return unavailable();
            }
            Some(permit)
        } else {
            None
        };
        match tokio::time::timeout(
            Duration::from_secs(60),
            self.pull_batch(&s, &actor, &items, merging),
        )
        .await
        {
            Ok(Ok((value, pending_ci))) => {
                if let Some(body) = pending_ci {
                    self.notify_ci_push_unlocked(&s.tenant, &actor, body).await;
                }
                crate::facet_read::json_response(value)
            }
            _ => unavailable(),
        }
    }

    async fn pull_batch(
        &self,
        s: &RepoSession,
        actor: &AuthenticatedIdentity,
        items: &[Comparison],
        merging: bool,
    ) -> Result<(Value, Option<Vec<u8>>)> {
        let lock = self.gw.policy.push_lock(s);
        let _write_guard = tokio::time::timeout(
            Duration::from_secs(self.gw.cfg.limits.push_queue_secs),
            lock.lock_owned(),
        )
        .await?;
        let snapshot = self
            .gw
            .policy
            .branches_locked(s)
            .await
            .map_err(|_| anyhow::anyhow!("snapshot"))?;
        let Some(policy) = self
            .resolve_main_policy(s, actor, &snapshot)
            .await
            .map_err(|_| anyhow::anyhow!("policy"))?
        else {
            return Ok((json!(vec![Value::Null; items.len()]), None));
        };
        let views = self
            .visible_branch_views_allow_empty(s, actor, &snapshot, &policy)
            .await
            .map_err(|_| anyhow::anyhow!("views"))?;
        let path = self
            .gw
            .facets
            .facets_repo_path(&s.cache_key())
            .await
            .map_err(|_| anyhow::anyhow!("repository"))?;
        let work = Work::new(&self.gw.cfg.state_dir, upstream_secret(s)).await?;
        work.borrow_objects_from_path(&path.join("objects"))?;
        let review = Review {
            work: &work,
            policy: &policy,
            views: &views,
            actor,
        };
        let mut out = Vec::new();
        for item in items {
            let value = review.inspect(item).await.unwrap_or(Value::Null);
            if merging && !value.is_null() {
                return self.merge_pull(s, &review, item, &value).await;
            }
            out.push(value);
        }
        ensure!(
            self.gw
                .policy
                .branches_only(s)
                .await
                .map_err(|_| anyhow::anyhow!("refresh"))?
                .heads
                == snapshot.heads,
            "branches moved"
        );
        Ok((Value::Array(out), None))
    }
}

impl Work {
    async fn combine(
        &self,
        parent: &str,
        base: &str,
        head: &str,
        strategy: &str,
        merger: &str,
    ) -> Result<String> {
        let tree = self
            .run(&[
                "-c",
                "merge.renames=false",
                "merge-tree",
                "--write-tree",
                &format!("--merge-base={base}"),
                parent,
                head,
            ])
            .await?;
        let tree = tree.trim();
        ensure!(is_commit_id(tree), "merge conflict");
        let object = if strategy == "rebase" {
            // These commits are already upstream: they keep the author recorded when they were
            // pushed, not the person who merges.
            let raw = self.run_bytes(&["cat-file", "commit", head], b"").await?;
            rewrite_commit(&raw, tree, parent, None)?.0
        } else {
            ensure!(matches!(strategy, "merge" | "squash"), "invalid strategy");
            // Deterministic reconstruction lets the coordinator durably record
            // the candidate before a second, fully revalidated publication call. The same
            // person makes both calls, and the date comes from the source commit.
            let date = self.run(&["show", "-s", "--format=%ct", head]).await?;
            let author = format!("{merger} {} +0000", date.trim().parse::<u64>()?);
            let second = if strategy == "merge" {
                format!("parent {head}\n")
            } else {
                String::new()
            };
            format!("tree {tree}\nparent {parent}\n{second}author {author}\ncommitter {author}\n\nIntegrate changes\n").into_bytes()
        };
        let id = self
            .run_bytes(&["hash-object", "-t", "commit", "-w", "--stdin"], &object)
            .await?;
        Ok(String::from_utf8(id)?.trim().to_owned())
    }
}

impl<
        T: TenantResolver + 'static,
        I: IdentityProvider + 'static,
        P: PolicyStore + 'static,
        F: FacetStore + 'static,
    > App<T, I, P, F>
{
    async fn prepare_pull(
        &self,
        s: &RepoSession,
        r: &Review<'_>,
        item: &Comparison,
        value: &Value,
    ) -> Result<String> {
        let e = item.expected.as_ref().context("missing revision")?;
        ensure!(
            value["evidence"] == serde_json::to_value(e)? && value["writable"] == true,
            "stale revision"
        );
        let strategy = item.strategy.as_deref().context("strategy")?;
        let policy = r.policy;
        let work = r.work;
        ensure!(
            work.range_bytes(&e.target, &e.head).await? <= self.gw.cfg.max_push_bytes,
            "source range too large"
        );
        let rights = self
            .gw
            .policy
            .rights_files_at(s, &policy.main_head)
            .await
            .map_err(|_| anyhow::anyhow!("rights"))?;
        let paths = self
            .gw
            .policy
            .all_paths_at(s, &e.target)
            .await
            .map_err(|_| anyhow::anyhow!("paths"))?;
        let main_paths = self
            .gw
            .policy
            .all_paths_at(s, &policy.main_head)
            .await
            .map_err(|_| anyhow::anyhow!("main paths"))?;
        let view = r
            .views
            .iter()
            .find(|v| v.branch == item.target)
            .context("target")?;
        let names = work
            .run(&["ls-tree", "-r", "-z", "--name-only", &view.tip])
            .await?;
        let visible = names.split_terminator('\0').collect();
        let ctx = PushContext {
            user: &policy.person,
            base: &policy.acl,
            base_rights: &rights,
            upstream_paths: &paths,
            max_file_bytes: self.gw.cfg.max_file_bytes,
        };
        let links = work.upstream_links(&e.target).await?;
        let check = |commits: &[PushCommit]| -> Result<()> {
            let refusals = if s.tenant.default_branch() == item.target {
                check_push_with_links(&ctx, commits, Some(&links))
            } else {
                check_branch_push_with_links(
                    &ctx,
                    commits,
                    &format!("refs/heads/{}", item.target),
                    &main_paths,
                    &visible,
                    Some(&links),
                )
            };
            ensure!(refusals.is_empty(), "push denied");
            Ok(())
        };
        let allowed: BTreeSet<_> = e.images.values().flatten().collect();
        let mut original = Vec::new();
        let mut generated = Vec::new();
        let mut parent = e.target.clone();
        let mut previous = &e.base;
        let range = work.range(&e.target, &e.head).await?;
        for row in &range {
            ensure!(row.len() == 2 && row[1] == *previous, "nonlinear source");
            let changes = work.changes(Some(previous), &row[0]).await?;
            original.push(PushCommit {
                id: row[0].clone(),
                changes,
            });
            previous = &row[0];
        }
        check(&original)?;
        let steps = if strategy == "rebase" {
            range
                .iter()
                .map(|row| (&row[1], &row[0]))
                .collect::<Vec<_>>()
        } else {
            vec![(&e.base, &e.head)]
        };
        let merger = author::canonical_identity(&policy.person, r.actor.email.as_deref());
        for (base, head) in steps {
            let id = work.combine(&parent, base, head, strategy, &merger).await?;
            let changes = work.changes(Some(&parent), &id).await?;
            ensure!(!changes.is_empty(), "empty result");
            ensure!(
                changes.iter().all(|c| allowed.contains(&c.path)
                    && (c.old.is_none()
                        || visible.contains(c.path.as_str())
                        || generated
                            .iter()
                            .any(|g: &PushCommit| g.changes.iter().any(|x| x.path == c.path)))),
                "out of scope"
            );
            parent = id.clone();
            generated.push(PushCommit { id, changes });
        }
        check(&generated)?;
        ensure!(
            work.range_bytes(&e.target, &parent).await? <= self.gw.cfg.max_push_bytes,
            "result too large"
        );
        Ok(parent)
    }

    async fn merge_pull(
        &self,
        s: &RepoSession,
        r: &Review<'_>,
        item: &Comparison,
        value: &Value,
    ) -> Result<(Value, Option<Vec<u8>>)> {
        let Ok(tip) = self.prepare_pull(s, r, item, value).await else {
            return Ok((json!([{"outcome":"refused"}]), None));
        };
        let Some(expected) = &item.publish else {
            return Ok((json!([{"intended":tip}]), None));
        };
        let head = r.tip(&item.target)?;
        let before = self
            .gw
            .policy
            .branches_only(s)
            .await
            .map_err(|_| anyhow::anyhow!("snapshot"))?;
        if expected != &tip
            || before.heads.get(&item.target).map(String::as_str) != Some(head)
            || before.heads.get(&item.source).map(String::as_str) != Some(r.tip(&item.source)?)
            || before.heads.get(s.tenant.default_branch()) != Some(&r.policy.main_head)
        {
            return Ok((json!([{"outcome":"refused"}]), None));
        }
        let direct = self.gw.policy.upstream_url(s);
        let remote = git_url(direct.as_deref().unwrap_or(&s.repo_url()));
        let target = &item.target;
        let lease = force_with_lease(target, head);
        let dest = format!("{tip}:refs/heads/{target}");
        let args = ["push", "--porcelain", "--no-verify", &lease, &remote, &dest];
        let mut inserted_provenance = Vec::new();
        if item.target != s.tenant.default_branch() {
            let range = format!("{head}..{tip}");
            let provenance = r.work.output(&["rev-list", &range]).await?;
            if !provenance.status.success() {
                return Ok((json!([{"outcome":"refused"}]), None));
            }
            let commits: Vec<String> = String::from_utf8_lossy(&provenance.stdout)
                .lines()
                .map(str::trim)
                .filter(|sha| is_commit_id(sha))
                .map(str::to_string)
                .collect();
            match self
                .gw
                .tenants
                .record_branch_pushers(&s.tenant, r.actor, &commits, &r.actor.person)
                .await
            {
                Ok(inserted) => inserted_provenance = inserted,
                Err(_) => return Ok((json!([{"outcome":"refused"}]), None)),
            }
        }
        let write = match r.work.output_with_auth(&args, upstream_secret(s)).await {
            Ok(o) => WriteCall::new(
                direct.is_some(),
                o.status.success(),
                &String::from_utf8_lossy(&o.stdout),
                &String::from_utf8_lossy(&o.stderr),
                target,
            ),
            Err(_) => WriteCall::failed(),
        };
        let read = || async {
            let observed = self
                .gw
                .policy
                .branches_only(s)
                .await
                .map_err(|_| anyhow::anyhow!("read-back"))?;
            observed
                .heads
                .get(target)
                .cloned()
                .context("target missing")
        };
        let tip = tip.as_str();
        let relate = |g: String| async move {
            self.gw
                .policy
                .branches_locked(s)
                .await
                .map_err(|_| anyhow::anyhow!("refresh"))?;
            r.work.relate_direct(&g, head, tip).await
        };
        let result = conclude(
            &write,
            read,
            relate,
            head,
            tip,
            &s.tenant.id,
            READ_BACK_BUDGET,
        )
        .await;
        let mut pending_ci = None;
        let outcome = match result.outcome {
            PushOutcome::Accepted => {
                if let Ok(snapshot) = self.gw.policy.branches_locked(s).await {
                    self.remember_branches(s, snapshot);
                }
                let mut changed_paths = r
                    .work
                    .delta(head, tip)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| d.path)
                    .collect::<Vec<_>>();
                changed_paths.sort();
                changed_paths.dedup();
                let mut unmerged_commits = Vec::new();
                let mut unmerged_commits_truncated = false;
                if item.target != s.tenant.default_branch() {
                    if let Ok(output) = r
                        .work
                        .output(&[
                            "rev-list",
                            "--max-count=513",
                            &format!("{}..{}", r.policy.main_head, tip),
                        ])
                        .await
                    {
                        unmerged_commits = String::from_utf8_lossy(&output.stdout)
                            .lines()
                            .filter(|sha| is_commit_id(sha))
                            .map(str::to_owned)
                            .collect();
                        if unmerged_commits.len() > 512 {
                            unmerged_commits.truncate(512);
                            unmerged_commits_truncated = true;
                        }
                    }
                }
                let body = serde_json::to_vec(&json!({"trigger_event": if item.target == s.tenant.default_branch() { "push:main" } else { "push:branch" }, "repo_id": s.tenant.repo, "ref": item.target, "head_sha": tip, "trigger_identity": r.actor.person, "changed_paths": changed_paths, "unmerged_commits": unmerged_commits, "unmerged_commits_truncated": unmerged_commits_truncated, "permissions_changed": item.target == s.tenant.default_branch() && changed_paths.iter().any(|path| path == ".permissions" || path.ends_with("/.permissions"))})).unwrap_or_default();
                pending_ci = Some(body);
                "merged"
            }
            PushOutcome::Unknown => "pending",
            PushOutcome::Refused { .. } => {
                if !inserted_provenance.is_empty() {
                    let _ = self
                        .gw
                        .tenants
                        .rollback_branch_pushers(
                            &s.tenant,
                            r.actor,
                            &inserted_provenance,
                            &r.actor.person,
                        )
                        .await;
                }
                "refused"
            }
        };
        audit::Write {
            operation: "merge",
            result: outcome,
            tenant: &s.tenant,
            identity: r.actor,
            person: Some(&r.policy.person),
            default_branch: Some(item.target == s.tenant.default_branch()),
            head_before: Some(head),
            head_after: (outcome == "merged").then_some(tip),
            refusals: match (outcome, result.failure) {
                ("refused", UpstreamFailure::Conflict) => vec![Code::FastForward],
                ("refused", _) => vec![Code::Upstream],
                _ => vec![],
            },
        }
        .record();
        Ok((json!([{"outcome":outcome}]), pending_ci))
    }
}
