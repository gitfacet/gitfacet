//! Caller-visible Git tags (ADR-031): upstream listing, advertisement, fetch staging, and the
//! signed read endpoint used by the web app. The push half lives in `push/tags.rs`.
//!
//! The engine decides what is visible (`gitfacet_engine::tags`). A hidden tag is never named
//! here, not even in a log line: it is absent, exactly like a tag that does not exist.

use std::collections::BTreeSet;
use std::path::Path;

use axum::body::Body;
use axum::http::{Request, Response};
use gitacl_core::{
    FacetStore, IdentityProvider, Oid, PolicyStore, RemoteTag, RepoSession, TenantResolver,
};
use gitfacet_engine::tags::{self, ProjectedTag, VisibleHead};
use serde_json::{json, Value};

use crate::facet_read::{bad_request, json_response};
use crate::pktline::AdvertisedTag;
use crate::proxy::{unavailable, App, BranchView, MainPolicySnapshot};
use crate::INTERNAL_FACET_TREE_MAX;

/// Uploads that include a tag need a staging repository, and a plain `git clone` asks for every
/// tag: the pool is larger than the one of multi-branch uploads.
pub(crate) const MAX_CONCURRENT_TAG_UPLOADS: usize = 64;
/// Message bytes at most in one listing. Later messages are left out and the answer says so.
const MAX_LISTED_MESSAGE_BYTES: usize = 2 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagsError {
    /// The upstream lists more tags than `GITACL_MAX_TAGS`.
    TooMany,
    Unavailable,
}

/// Tags in the form the Git advertisement needs.
pub(crate) struct AdvertisedTags(Vec<(String, String, Option<String>)>);

impl AdvertisedTags {
    /// `peel`: also announce the commit of annotated tags (upload-pack does, receive-pack not).
    pub(crate) fn new(tags: &[ProjectedTag], peel: bool) -> Self {
        Self(
            tags.iter()
                .map(|tag| {
                    (
                        tag.name.clone(),
                        tag.oid.to_string(),
                        (peel && tag.annotated()).then(|| tag.target.to_string()),
                    )
                })
                .collect(),
        )
    }

    pub(crate) fn lines(&self) -> Vec<AdvertisedTag<'_>> {
        self.0
            .iter()
            .map(|(name, oid, peeled)| AdvertisedTag {
                name,
                oid,
                peeled: peeled.as_deref(),
            })
            .collect()
    }
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    /// Raw upstream listing. Contains hidden tags: never send any of it to a caller.
    pub(crate) async fn upstream_tags(&self, s: &RepoSession) -> Result<Vec<RemoteTag>, TagsError> {
        self.gw.policy.source().tags(s).await.map_err(|_| {
            tracing::error!(
                error_kind = "tags_unavailable",
                "ALERT upstream tags unavailable"
            );
            TagsError::Unavailable
        })
    }

    /// Tags the caller may see, given the branches this request already found visible.
    pub(crate) async fn caller_tags(
        &self,
        s: &RepoSession,
        policy: &MainPolicySnapshot,
        views: &[BranchView],
    ) -> Result<Vec<ProjectedTag>, TagsError> {
        if views.is_empty() {
            return Ok(Vec::new());
        }
        let listed = self.upstream_tags(s).await?;
        let limit = self.gw.cfg.limits.max_tags;
        if listed.len() > limit {
            tracing::error!(
                tags = listed.len(),
                tags_limit = limit,
                error_kind = "tags_ceiling",
                "ALERT tags ceiling"
            );
            return Err(TagsError::TooMany);
        }
        let annotated = annotated_objects(&listed);
        self.project_tags(s, policy, views, listed, &annotated)
            .await
    }

    /// Filter and rewrite `candidates`. `annotated` holds every tag object the upstream lists.
    pub(crate) async fn project_tags(
        &self,
        s: &RepoSession,
        policy: &MainPolicySnapshot,
        views: &[BranchView],
        candidates: Vec<RemoteTag>,
        annotated: &BTreeSet<Oid>,
    ) -> Result<Vec<ProjectedTag>, TagsError> {
        let Some(periods) = &policy.periods else {
            return Ok(Vec::new());
        };
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let key = s.cache_key();
        let facets_store = &self.gw.facets;
        let guard = facets_store.acquire_reader_guard(&key).await;
        let main = facets_store.main_repo_path(&key).await;
        let facets = facets_store.facets_repo_path(&key).await;
        let (Ok(guard), Ok(main), Ok(facets)) = (guard, main, facets) else {
            return Err(TagsError::Unavailable);
        };
        let filter = periods.filter_hash;
        let heads = visible_heads(views);
        let main_path = main.clone();
        let (visible, missing) = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let visible = tags::visible_tags(&main_path, &facets, &filter, &heads, candidates)?;
            let missing = tags::missing_tag_objects(&main_path, &visible)?;
            Ok::<_, gitacl_core::EngineError>((visible, missing))
        })
        .await
        .map_err(|_| TagsError::Unavailable)?
        .map_err(|_| {
            facets_store.recheck_facets(&key);
            TagsError::Unavailable
        })?;
        if !missing.is_empty()
            && self
                .gw
                .policy
                .source()
                .fetch_tag_objects(s, &missing, annotated)
                .await
                .is_err()
        {
            // The tags whose object is already here are still served.
            tracing::error!(
                error_kind = "tag_objects_unavailable",
                "ALERT annotated tag objects unavailable"
            );
        }
        tokio::task::spawn_blocking(move || tags::project_tags(&main, visible))
            .await
            .map_err(|_| TagsError::Unavailable)?
            .map_err(|_| TagsError::Unavailable)
    }

    async fn facet_tags_response(&self, value: Value) -> Response<Body> {
        let found = match self.caller_heads(&value, "tags").await {
            Ok(found) => found,
            Err(response) => return response,
        };
        let status = |status: &str| {
            json_response(
                json!({"status": status, "default_branch": found.default_branch, "tags": []}),
            )
        };
        let tags = match self
            .caller_tags(&found.session, &found.policy, &found.views)
            .await
        {
            Ok(tags) => tags,
            Err(TagsError::TooMany) => return status("too_many_tags"),
            Err(TagsError::Unavailable) => return unavailable(),
        };
        if tags.is_empty() {
            return status("empty");
        }
        let mut left = MAX_LISTED_MESSAGE_BYTES;
        let mut truncated = false;
        let items: Vec<Value> = tags
            .iter()
            .map(|tag| {
                let message = tag.message.as_deref().filter(|message| {
                    let fits = message.len() <= left;
                    left -= if fits { message.len() } else { 0 };
                    truncated |= !fits;
                    fits
                });
                json!({
                    "name": tag.name,
                    "oid": tag.oid.to_string(),
                    "target_oid": tag.target.to_string(),
                    "annotated": tag.annotated(),
                    "tagger": tag.tagger,
                    "message": message,
                })
            })
            .collect();
        json_response(json!({
            "status": "ok",
            "default_branch": found.default_branch,
            "tags": items,
            "messages_truncated": truncated,
        }))
    }

    /// `POST /internal/facet/tags`, signed by the web app on behalf of one caller.
    pub(crate) async fn internal_facet_tags(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/facet/tags", INTERNAL_FACET_TREE_MAX)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        match serde_json::from_slice::<Value>(&body) {
            Ok(value) => self.facet_tags_response(value).await,
            Err(_) => bad_request("invalid_json"),
        }
    }
}

/// Every tag object the upstream lists, to keep the ones already fetched.
pub(crate) fn annotated_objects(listed: &[RemoteTag]) -> BTreeSet<Oid> {
    listed
        .iter()
        .filter(|tag| tag.peeled.is_some())
        .map(|tag| tag.oid)
        .collect()
}

pub(crate) fn visible_heads(views: &[BranchView]) -> Vec<VisibleHead> {
    views
        .iter()
        .filter_map(|view| {
            Some(VisibleHead {
                upstream: Oid::from_hex(&view.head).ok()?,
                facet: Oid::from_hex(&view.tip).ok()?,
            })
        })
        .collect()
}

/// Write the wanted tags into an upload staging repository, under the `staged` namespace.
pub(crate) async fn stage_tags(dir: &Path, wanted: &[ProjectedTag]) -> Result<(), ()> {
    if wanted.is_empty() {
        return Ok(());
    }
    let (dir, wanted) = (dir.to_path_buf(), wanted.to_vec());
    tokio::task::spawn_blocking(move || {
        tags::write_tag_objects(&dir, wanted.iter().filter_map(|tag| tag.object.as_deref()))
            .map_err(|_| ())?;
        // One file instead of one process per ref: a clone may ask for thousands of tags.
        let refs: String = wanted
            .iter()
            .enumerate()
            .map(|(index, tag)| {
                format!(
                    "{} refs/namespaces/staged/refs/tags/want-{index}\n",
                    tag.oid
                )
            })
            .collect();
        std::fs::write(dir.join("packed-refs"), refs).map_err(|_| ())
    })
    .await
    .map_err(|_| ())?
}
