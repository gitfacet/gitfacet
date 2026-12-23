//! Tag pushes (ADR-031). One tag per push, on a commit the caller already sees.
//!
//! Creating a tag needs write access to every file its commit changed, or root administration.
//! Moving or deleting one is for root administrators only. The refusals never tell a commit or a
//! tag that is hidden from one that does not exist.
use super::*;
use crate::proxy::MainPolicySnapshot;
use crate::tags::{annotated_objects, visible_heads};
use gitacl_core::RemoteTag;
use gitfacet_engine::tags::{
    source_commit, touched_paths, valid_tag_name, visible_commits, TagObject, VisibleHead,
    MAX_TAG_OBJECT_BYTES,
};

const CREATE_DENIED: &str =
    "you can only tag a commit you can see and whose changed files you can all write";
const CHANGE_DENIED: &str =
    "only an administrator of the whole repository can move or delete a tag";
const TAG_CHANGED: &str = "the tag changed or does not exist: run git fetch --tags and try again";
const NAME_UNAVAILABLE: &str = "this tag name cannot be used";
const TOO_MANY_TAGS: &str = "tag limit reached";
const BAD_TAG: &str = "a tag must point directly at a commit, carry the same name as its ref, have a valid tagger, and a message of at most 64 KiB";
const EXTRA_OBJECTS: &str =
    "this push carries more than the tag itself: run git fetch, then push the tag again";
const SIGNATURE_REMOVED: &str = "git-acl: warning: the signature of this tag was removed: it cannot stay valid once the tag is adapted to each reader";
const PACK_HEADER_LEN: u64 = 12;

/// Tag name of a single, valid `refs/tags/<name>` command.
pub(super) fn command_tag(name: &str) -> Option<&str> {
    name.strip_prefix("refs/tags/")
        .filter(|tag| valid_tag_name(tag))
}

pub(super) fn outcome_unknown(tag: &str) -> String {
    format!(
        "git-acl: push outcome unknown: run git ls-remote --tags origin to check the state of tag {tag}"
    )
}

/// A name is taken when the tag exists, or when Git could not store both names (`v1` and `v1/a`).
fn name_taken(listed: &[RemoteTag], name: &str) -> bool {
    let below = |parent: &str, child: &str| {
        child
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    listed
        .iter()
        .any(|tag| tag.name == name || below(&tag.name, name) || below(name, &tag.name))
}

/// Number of objects a received pack declares.
fn pack_objects(pack: &PackFile) -> Result<u32> {
    use std::io::Read;
    if pack.len < PACK_HEADER_LEN {
        return Ok(0);
    }
    let mut header = [0u8; PACK_HEADER_LEN as usize];
    pack.open()?.read_exact(&mut header)?;
    Ok(u32::from_be_bytes([
        header[8], header[9], header[10], header[11],
    ]))
}

/// What the client asks the tag to be, in terms of its own view.
struct Proposed {
    /// Facet commit the tag points at.
    facet: Oid,
    /// The client's tag object, for an annotated tag.
    object: Option<TagObject>,
}

impl Work {
    /// Read and check the object of a tag push. `Err` is the fixed refusal text.
    async fn proposed_tag(
        &self,
        cmd: &pktline::RefCommand,
        name: &str,
        pack: &PackFile,
        max_pack: u64,
    ) -> Result<Result<Proposed, (Code, &'static str)>> {
        let objects = pack_objects(pack)?;
        if objects > 1 {
            return Ok(Err((Code::Format, EXTRA_OBJECTS)));
        }
        if objects == 1 && self.index_pack(pack, max_pack).await.is_err() {
            return Ok(Err((Code::Format, BAD_PACK)));
        }
        let kind = self.object_type(&cmd.new).await;
        match kind.as_deref() {
            Some("commit") if objects == 1 => Ok(Err((Code::Format, EXTRA_OBJECTS))),
            Some("commit") => Ok(Ok(Proposed {
                facet: Oid::from_hex(&cmd.new).map_err(anyhow::Error::msg)?,
                object: None,
            })),
            Some("tag") => {
                let size = self.run(&["cat-file", "-s", &cmd.new]).await?;
                if size.trim().parse::<u64>().unwrap_or(u64::MAX) > MAX_TAG_OBJECT_BYTES {
                    return Ok(Err((Code::Format, BAD_TAG)));
                }
                let raw = self.run_bytes(&["cat-file", "tag", &cmd.new], b"").await?;
                let valid = TagObject::parse(&raw).filter(|tag| {
                    tag.kind == "commit"
                        && tag.name == name
                        && tag.tagger.is_some()
                        && tag.rewrite(name, tag.object).is_some()
                });
                Ok(match valid {
                    Some(tag) => Ok(Proposed {
                        facet: tag.object,
                        object: Some(tag),
                    }),
                    None => Err((Code::Format, BAD_TAG)),
                })
            }
            // Missing, or not a commit: the same answer as a commit the caller cannot see.
            _ => Ok(Err((Code::Unauthorized, CREATE_DENIED))),
        }
    }
}

/// Upstream commit behind facet commit `facet`, if a tag may point at it for this caller.
fn taggable_commit(
    main: &Path,
    facets: &Path,
    policy: &MainPolicySnapshot,
    heads: &[VisibleHead],
    facet: Oid,
) -> Result<Option<Oid>> {
    let Some(periods) = &policy.periods else {
        return Ok(None);
    };
    let filter = &periods.filter_hash;
    let failed = |_| anyhow::anyhow!("tag target not readable");
    let Some(source) = source_commit(main, facets, filter, facet).map_err(failed)? else {
        return Ok(None);
    };
    let visible = visible_commits(main, facets, filter, heads, [source]).map_err(failed)?;
    if visible.get(&source) != Some(&facet) {
        return Ok(None);
    }
    if policy.acl.is_admin(&policy.person) {
        return Ok(Some(source));
    }
    let paths = touched_paths(main, source).map_err(failed)?;
    let writable = !paths.is_empty()
        && paths
            .iter()
            .all(|path| policy.acl.file_role(&policy.person, path) >= Some(acl::Role::Write));
    Ok(writable.then_some(source))
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_tag_push(
        &self,
        s: &RepoSession,
        user: &str,
        identity: &AuthenticatedIdentity,
        cmd: &pktline::RefCommand,
        work: Work,
        pack: &PackFile,
        seen: &Seen,
    ) -> Result<Verdict> {
        let name = command_tag(&cmd.name).context("validated tag command")?;
        let refuse =
            |code: Code, why: &str| Ok(Verdict::Refused(vec![Refusal::with(&cmd.name, code, why)]));
        let creating = cmd.old == ZERO_ID;
        if cmd.is_delete() && (creating || pack.len != 0) {
            return Ok(Verdict::Refused(vec![Refusal::new(
                &cmd.name,
                Code::Branch,
            )]));
        }
        let _write_guard = match self.queue_for_write(s).await {
            Ok(guard) => guard,
            Err(busy) => return Ok(busy),
        };
        let snapshot = match self.gw.policy.branches_locked(s).await {
            Ok(snapshot) => snapshot,
            Err(e) => return Ok(Verdict::Http(self.rules_failure(s, user, &e).await)),
        };
        let policy = match self.resolve_main_policy(s, identity, &snapshot).await {
            Ok(Some(policy)) => policy,
            Ok(None) => return refuse(Code::Unauthorized, CREATE_DENIED),
            Err(response) => return Ok(Verdict::Http(response)),
        };
        let _ = seen.person.set(policy.person.clone());
        // Decided before looking at the tag, so the answer says nothing about it.
        if !creating && !policy.acl.is_admin(&policy.person) {
            return refuse(Code::Unauthorized, CHANGE_DENIED);
        }
        if !policy.acl.may_write_somewhere(&policy.person) {
            return refuse(Code::Unauthorized, CREATE_DENIED);
        }
        if creating {
            if let Some(denied) = self.limit_ref_creation(s, identity, &cmd.name, "tag") {
                return Ok(denied);
            }
        }
        let views = match self
            .visible_branch_views(s, identity, &snapshot, &policy)
            .await
        {
            Ok(views) => views,
            Err(response) => return Ok(Verdict::Http(response)),
        };
        let Ok(listed) = self.upstream_tags(s).await else {
            return Ok(Verdict::Http(unavailable()));
        };
        let base = if creating {
            ZERO_ID.to_string()
        } else {
            let current: Vec<RemoteTag> = listed
                .iter()
                .filter(|tag| tag.name == name)
                .cloned()
                .collect();
            let Ok(current) = self
                .project_tags(s, &policy, &views, current, &annotated_objects(&listed))
                .await
            else {
                return Ok(Verdict::Http(unavailable()));
            };
            match current.first() {
                Some(tag) if tag.oid.to_hex() == cmd.old => tag.upstream.to_hex(),
                _ => return refuse(Code::Branch, TAG_CHANGED),
            }
        };
        let _ = seen.head.set(base.clone());
        let store_error = |e: gitacl_core::EngineError| anyhow::anyhow!(e.to_string());
        let key = s.cache_key();
        let facets = self
            .gw
            .facets
            .facets_repo_path(&key)
            .await
            .map_err(store_error)
            .context(PushStep("facets_path"))?;
        let main = self
            .gw
            .facets
            .main_repo_path(&key)
            .await
            .map_err(store_error)
            .context(PushStep("main_path"))?;
        // A second repository holds what goes upstream: nothing the client sent is forwarded.
        let outgoing = Work::new(&self.gw.cfg.state_dir, upstream_secret(s))
            .await
            .context(PushStep("replay_setup"))?;
        outgoing
            .borrow_objects_from_path(&main.join("objects"))
            .context(PushStep("replay_setup"))?;
        let (mut note, mut recorded_as) = (None, None);
        let tip = if cmd.is_delete() {
            ZERO_ID.to_string()
        } else {
            let tips = views.iter().map(|view| view.tip.as_str()).collect();
            work.import_facet_commits(&facets, &tips)
                .await
                .context(PushStep("import_view"))?;
            let mut proposed = match work
                .proposed_tag(cmd, name, pack, self.gw.cfg.max_push_bytes)
                .await?
            {
                Ok(proposed) => proposed,
                Err((code, why)) => return refuse(code, why),
            };
            let (policy_, heads, facet) = (policy.clone(), visible_heads(&views), proposed.facet);
            let source = tokio::task::spawn_blocking(move || {
                taggable_commit(&main, &facets, &policy_, &heads, facet)
            })
            .await?
            .inspect_err(|_| self.gw.facets.recheck_facets(&key))
            .context(PushStep("tag_target"))?;
            let Some(source) = source else {
                return refuse(Code::Unauthorized, CREATE_DENIED);
            };
            if creating {
                // Only a caller allowed to tag this commit learns that the name is taken.
                if name_taken(&listed, name) {
                    return refuse(Code::Branch, NAME_UNAVAILABLE);
                }
                if listed.len() >= self.gw.cfg.limits.max_tags {
                    return refuse(Code::Branch, TOO_MANY_TAGS);
                }
            }
            match &mut proposed.object {
                None => source.to_hex(),
                Some(object) => {
                    let declared = object.tagger.take().context("validated tagger")?;
                    let (who, date) = author::split_identity(declared.as_bytes())?;
                    let tagger =
                        author::canonical_identity(&policy.person, identity.email.as_deref());
                    object.tagger = Some(format!("{tagger} {}", std::str::from_utf8(date)?));
                    recorded_as = (who != tagger.as_bytes()).then_some(tagger);
                    let body = object
                        .rewrite(name, source)
                        .context("validated tag message")?;
                    note = object.is_signed().then_some(SIGNATURE_REMOVED);
                    let id = outgoing
                        .run_bytes(&["hash-object", "-t", "tag", "-w", "--stdin"], &body)
                        .await
                        .context(PushStep("tag_object"))?;
                    String::from_utf8(id)?.trim().to_string()
                }
            }
        };

        let direct_upstream = self.gw.policy.upstream_url(s);
        let upstream = git_url(direct_upstream.as_deref().unwrap_or(&s.repo_url()));
        let lease = format!(
            "--force-with-lease={}:{}",
            cmd.name,
            if creating { "" } else { &base }
        );
        let target = format!("{}:{}", if cmd.is_delete() { "" } else { &tip }, cmd.name);
        if !write_starting() {
            tracing::info!(user_id = %log_id(user), "push cancelled before the upstream write: nothing written");
            return std::future::pending().await;
        }
        // The rights were read from this main: refuse if it moved in the meantime.
        match self.gw.policy.branches_only(s).await {
            Ok(fresh) if fresh.heads.get(s.tenant.default_branch()) == Some(&policy.main_head) => {}
            Ok(_) => return refuse(Code::Branch, "the repository changed: try again"),
            Err(e) => return Ok(Verdict::Http(self.rules_failure(s, user, &e).await)),
        }
        let write = match outgoing
            .output_with_auth(
                &[
                    "push",
                    "--porcelain",
                    "--no-verify",
                    &lease,
                    &upstream,
                    &target,
                ],
                upstream_secret(s),
            )
            .await
        {
            Ok(output) => {
                let ok = output.status.success();
                let refusal = (!ok)
                    .then(|| {
                        porcelain_refusal(&String::from_utf8_lossy(&output.stdout), &[&cmd.name])
                    })
                    .flatten();
                WriteCall {
                    ok,
                    lease_conflict: refusal.as_deref() == Some("stale info"),
                    refusal,
                    stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                }
            }
            Err(_) => WriteCall::failed(),
        };
        if !write.ok {
            tracing::warn!(user_id = %log_id(user), answered = write.refusal.is_some(), "tag write rejected by upstream: {}", upstream_summary(&write.stderr));
        }
        // The upstream decides, exactly as for a branch: read the tag back whatever the call said.
        let read = || async {
            let listed = self
                .upstream_tags(s)
                .await
                .map_err(|_| anyhow::anyhow!("tag not readable"))?;
            Ok(listed
                .iter()
                .find(|tag| tag.name == name)
                .map_or_else(|| ZERO_ID.to_string(), |tag| tag.oid.to_hex()))
        };
        let rejected = write.lease_conflict || write.refusal.is_some();
        // A tag has no history: another value never proves that this write went through.
        let relate = |_| async move {
            Ok(if rejected {
                Observed::Moved
            } else {
                Observed::Unknown
            })
        };
        let done = conclude(
            &write,
            read,
            relate,
            &base,
            &tip,
            &s.tenant.id,
            READ_BACK_BUDGET,
        )
        .await;
        evict_refused_token(&write, done.outcome, &s.tenant.id, &s.tenant.repo, || {
            self.gw.tenants.upstream_denied(&s.tenant)
        })
        .await;
        match done.outcome {
            PushOutcome::Accepted => Ok(Verdict::Accepted {
                tip,
                note,
                recorded_as,
            }),
            PushOutcome::Unknown => Ok(Verdict::Unknown),
            PushOutcome::Refused { .. } if done.failure == UpstreamFailure::Conflict => refuse(
                Code::Branch,
                if creating {
                    NAME_UNAVAILABLE
                } else {
                    TAG_CHANGED
                },
            ),
            PushOutcome::Refused { .. } => refuse(Code::Upstream, done.failure.explanation()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_commands_follow_git_ref_rules() {
        for ok in ["refs/tags/v1", "refs/tags/release/2026.1", "refs/tags/été"] {
            assert!(command_tag(ok).is_some(), "{ok}");
        }
        let long = format!("refs/tags/{}", "a".repeat(256));
        for bad in [
            "refs/tags/",
            "refs/tags/a..b",
            "refs/tags/a.lock",
            "refs/tags/a.lock/b",
            "refs/tags/.a",
            "refs/tags/a\u{7}",
            "refs/tags/a b",
            "refs/tags/v1^{}",
            "refs/tags/-x",
            "refs/tags/a@{1}",
            "refs/tags//a",
            "refs/heads/v1",
            "refs/notes/a",
            &long,
        ] {
            assert!(command_tag(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn names_git_cannot_store_together_are_taken() {
        let listed = ["v1", "release/1"].map(|name| RemoteTag {
            name: name.into(),
            oid: Oid::ZERO,
            peeled: None,
        });
        for taken in ["v1", "v1/a", "release"] {
            assert!(name_taken(&listed, taken), "{taken}");
        }
        for free in ["v2", "v10", "release/2", "rel"] {
            assert!(!name_taken(&listed, free), "{free}");
        }
    }
}
