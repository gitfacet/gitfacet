//! HMAC-authenticated native facet reads for the web control plane and MCP.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use gitacl_core::{
    AuthenticatedIdentity, FacetStore, RepoPath, RepoSession, RequestTarget, TenantError,
};
use serde_json::{json, Value};

use crate::proxy::{text, App, BranchState};
use crate::{INTERNAL_FACET_BLOBS_MAX, INTERNAL_FACET_BLOB_MAX, INTERNAL_FACET_TREE_MAX};

const MAX_RIGHTS_FILE_BYTES: usize = 64 * 1024;
const MAX_BLOB_PATHS: usize = 64;

fn bad_request(message: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header("content-type", "application/json")
        .body(Body::from(json!({"error": message}).to_string()))
        .unwrap()
}

fn json_response(value: Value) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .header("cache-control", "no-store, private")
        .body(Body::from(value.to_string()))
        .unwrap()
}

fn not_found() -> Response<Body> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"error":"not_found"}"#))
        .unwrap()
}

fn caller(value: &Value) -> Result<AuthenticatedIdentity, &'static str> {
    let c = value.get("caller").ok_or("invalid_caller")?;
    let sub = c
        .get("sub")
        .and_then(Value::as_str)
        .filter(|s| gitacl_core::is_external_subject(s))
        .ok_or("invalid_caller")?;
    let issuer = c
        .get("iss")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let emails = c
        .get("emails")
        .and_then(Value::as_array)
        .ok_or("invalid_caller")?;
    let emails = emails
        .iter()
        .map(|email| {
            email
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("invalid_caller")?;
    let person = emails
        .first()
        .map(|email| {
            gitacl_core::person_id_from_email_local(email.split('@').next().unwrap_or("member"))
        })
        .unwrap_or_else(|| "member".to_string());
    Ok(AuthenticatedIdentity {
        person,
        external_subject: sub.to_string(),
        issuer,
        email: emails.first().cloned(),
        machine: sub.starts_with("mch_"),
        secret_id: None,
    })
}

fn request_fields(value: &Value) -> Result<(&str, &str, AuthenticatedIdentity), &'static str> {
    let repo_path = value
        .get("repo_path")
        .and_then(Value::as_str)
        .ok_or("invalid_repo_path")?;
    let branch = value
        .get("branch")
        .and_then(Value::as_str)
        .ok_or("invalid_branch")?;
    let identity = caller(value)?;
    Ok((repo_path, branch, identity))
}

fn policy_path(path: &str) -> bool {
    path == ".permissions" || path.ends_with("/.permissions") || path.starts_with(".org/")
}

fn visible_path(path: &str) -> bool {
    !path.starts_with(".org/")
}

fn tree_json(tree: &gitacl_core::FacetTree, expose_policy: bool) -> Vec<Value> {
    tree.entries
        .iter()
        .filter(|entry| expose_policy || visible_path(&entry.path))
        .map(|entry| {
            let mut item =
                json!({"path": entry.path, "type": if entry.is_dir { "dir" } else { "file" }});
            if let Some(size) = entry.size {
                item["size"] = json!(size);
            }
            if let Some(sha) = entry.sha {
                item["sha"] = json!(sha.to_hex());
            }
            item
        })
        .collect()
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: gitacl_core::TenantResolver + 'static,
    I: gitacl_core::IdentityProvider + 'static,
    P: gitacl_core::PolicyStore + 'static,
    F: FacetStore + 'static,
{
    async fn facet_session(
        &self,
        value: &Value,
    ) -> Result<(RepoSession, AuthenticatedIdentity, String), Response<Body>> {
        let (repo_path, branch, identity) = request_fields(value).map_err(bad_request)?;
        let repo = RepoPath::parse(repo_path).ok_or_else(|| bad_request("invalid_repo_path"))?;
        let target = RequestTarget {
            host: "internal",
            repo_path: &repo,
        };
        let resolution = self
            .gw
            .tenants
            .resolve(&target, &identity)
            .await
            .map_err(|error| match error {
                TenantError::Unknown => not_found(),
                TenantError::Unavailable(_) => text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: service unavailable",
                ),
            })?;
        if branch != resolution.tenant.default_branch() {
            return Err(bad_request("branch must be the tenant default branch"));
        }
        let session = RepoSession::native(
            resolution.tenant,
            resolution.upstream,
            self.gw.cfg.upstream_url.clone(),
        );
        Ok((session, identity, branch.to_string()))
    }

    async fn facet_tree_response(&self, value: Value) -> Response<Body> {
        let (session, identity, branch) = match self.facet_session(&value).await {
            Ok(v) => v,
            Err(response) => return response,
        };
        let include_policy_texts = value
            .get("include_policy_texts")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let snapshot = match self.current_branches(&session).await {
            Ok(v) => v,
            Err(response) => return response,
        };
        let Some(head) = snapshot.default_head(&branch).map(str::to_string) else {
            return json_response(
                json!({"status":"empty","me":null,"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
            );
        };
        let state = match self
            .ensure_facet_view(&session, &identity, &branch, &head)
            .await
        {
            Ok(v) => v,
            Err(response) => return response,
        };
        let BranchState::Visible(view) = state else {
            return json_response(
                json!({"status": if matches!(state, BranchState::Hidden) { "hidden" } else { "empty" }, "me":null,"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
            );
        };
        let Ok(tip) = gitacl_core::Oid::from_hex(&view.tip) else {
            return text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl: invalid facet commit",
            );
        };
        let _guard = match self
            .gw
            .facets
            .acquire_reader_guard(&session.cache_key())
            .await
        {
            Ok(g) => g,
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: facet unavailable",
                )
            }
        };
        let tree = match self.gw.facets.read_tree(&session.cache_key(), tip).await {
            Ok(v) => v,
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: facet unavailable",
                )
            }
        };
        let mut policy_files = BTreeMap::new();
        let mut acl_files = Vec::new();
        for entry in tree
            .entries
            .iter()
            .filter(|entry| !entry.is_dir && policy_path(&entry.path))
        {
            let Some(blob) = self
                .gw
                .facets
                .read_blob(&session.cache_key(), tip, &entry.path)
                .await
                .ok()
                .flatten()
            else {
                continue;
            };
            if blob.bytes.len() > MAX_RIGHTS_FILE_BYTES {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: rights file too large",
                );
            }
            let Ok(text_value) = String::from_utf8(blob.bytes) else {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: invalid rights file",
                );
            };
            acl_files.push((entry.path.clone(), text_value.clone()));
            policy_files.insert(entry.path.clone(), text_value);
        }
        let acl = match acl::Acl::from_files(
            acl_files
                .iter()
                .map(|(path, text)| (path.as_str(), text.as_str())),
        ) {
            Ok(v) => v,
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: invalid rights files",
                )
            }
        };
        let me = match Self::resolve_name(&acl, &identity) {
            Ok(person) => person,
            Err(_) => {
                return json_response(
                    json!({"status":"hidden","me":null,"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
                )
            }
        };
        let is_repo_admin = acl.is_admin(&me);
        let mut roles = BTreeMap::new();
        let mut folder_admin = false;
        for entry in &tree.entries {
            let role = if entry.is_dir {
                acl.dir_role(&me, &entry.path)
            } else {
                acl.file_role(&me, &entry.path)
            };
            if role == Some(acl::Role::Admin) && entry.is_dir {
                folder_admin = true;
            }
            if let Some(role) = role {
                roles.insert(entry.path.clone(), format!("{role:?}").to_lowercase());
            }
        }
        let privileged = is_repo_admin || folder_admin;
        if !include_policy_texts || !privileged {
            policy_files.retain(|path, _| !path.starts_with(".org/"));
        }
        if !include_policy_texts {
            policy_files.clear();
        }
        let directory_summary = privileged.then(|| json!({
            "people": acl.users.iter().filter(|(_, entry)| entry.kind == acl::IdentityKind::User).map(|(name, _)| name).cloned().collect::<Vec<_>>(),
            "services": acl.users.iter().filter(|(_, entry)| entry.kind == acl::IdentityKind::Service).map(|(name, _)| name).cloned().collect::<Vec<_>>(),
            "groups": std::iter::once("@all".to_string()).chain(acl.groups.keys().filter(|name| name.as_str() != "all").map(|name| format!("@{name}"))).collect::<Vec<_>>(),
            "hidden_parent_dirs": !is_repo_admin && folder_admin,
        }));
        if !privileged {
            roles.retain(|path, _| visible_path(path));
        }
        json_response(
            json!({"status":"ok","me":me,"is_repo_admin":is_repo_admin,"facet_commit":tip.to_hex(),"entries":tree_json(&tree, privileged),"policy_files":policy_files,"roles":roles,"directory_summary":directory_summary}),
        )
    }

    async fn facet_blob_response(&self, value: Value, many: bool) -> Response<Body> {
        let (session, identity, branch) = match self.facet_session(&value).await {
            Ok(v) => v,
            Err(response) => return response,
        };
        let snapshot = match self.current_branches(&session).await {
            Ok(v) => v,
            Err(response) => return response,
        };
        let Some(head) = snapshot.default_head(&branch).map(str::to_string) else {
            return not_found();
        };
        let state = match self
            .ensure_facet_view(&session, &identity, &branch, &head)
            .await
        {
            Ok(v) => v,
            Err(response) => return response,
        };
        let BranchState::Visible(view) = state else {
            return not_found();
        };
        let Ok(tip) = gitacl_core::Oid::from_hex(&view.tip) else {
            return not_found();
        };
        let paths = if many {
            value
                .get("paths")
                .and_then(Value::as_array)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            value
                .get("path")
                .and_then(Value::as_str)
                .map(|path| vec![path.to_string()])
                .unwrap_or_default()
        };
        if paths.is_empty()
            || paths.len() > MAX_BLOB_PATHS
            || paths.iter().any(|path| {
                path.len() > 4096
                    || path
                        .split('/')
                        .any(|part| part == ".." || part == "." || part.is_empty())
            })
        {
            return if many {
                bad_request("invalid_paths")
            } else {
                not_found()
            };
        }
        let _guard = match self
            .gw
            .facets
            .acquire_reader_guard(&session.cache_key())
            .await
        {
            Ok(g) => g,
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: facet unavailable",
                )
            }
        };
        // The materialized tree is already filtered, but policy metadata is retained for
        // projection bookkeeping. Keep `.org` unavailable to ordinary readers even when it is
        // present in that metadata. Repository and folder administrators may inspect it.
        let admin_view = match self.gw.policy.rules_at(&session, &head).await {
            Ok(acl) => {
                let Ok(person) = Self::resolve_name(&acl, &identity) else {
                    return not_found();
                };
                acl.is_admin(&person)
                    || acl
                        .perms
                        .keys()
                        .any(|dir| acl.dir_role(&person, dir) == Some(acl::Role::Admin))
            }
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: access rules unavailable",
                )
            }
        };
        let mut blobs = serde_json::Map::new();
        for path in paths {
            if path.starts_with(".org/") && !admin_view {
                blobs.insert(path, Value::Null);
                continue;
            }
            let value = match self
                .gw
                .facets
                .read_blob(&session.cache_key(), tip, &path)
                .await
            {
                Ok(Some(blob)) => {
                    if blob.bytes.len() > INTERNAL_FACET_BLOB_MAX {
                        return text(StatusCode::PAYLOAD_TOO_LARGE, "git-acl: blob too large");
                    }
                    json!({"blob_sha":blob.sha.to_hex(),"size":blob.bytes.len(),"content_base64":base64::engine::general_purpose::STANDARD.encode(blob.bytes)})
                }
                Ok(None) => Value::Null,
                Err(_) => {
                    return text(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "git-acl: facet unavailable",
                    )
                }
            };
            blobs.insert(path, value);
        }
        if many {
            json_response(json!({"facet_commit":tip.to_hex(),"blobs":blobs}))
        } else if blobs.values().next().is_some_and(Value::is_null) {
            not_found()
        } else {
            let mut response = blobs
                .into_iter()
                .next()
                .unwrap()
                .1
                .as_object()
                .cloned()
                .unwrap_or_default();
            response.insert("facet_commit".to_string(), json!(tip.to_hex()));
            json_response(Value::Object(response))
        }
    }

    pub(crate) async fn internal_facet_tree(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/facet/tree", INTERNAL_FACET_TREE_MAX)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value = match serde_json::from_slice::<Value>(&body) {
            Ok(value) => value,
            Err(_) => return bad_request("invalid_json"),
        };
        self.facet_tree_response(value).await
    }

    pub(crate) async fn internal_facet_blob(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/facet/blob", INTERNAL_FACET_BLOB_MAX)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value = match serde_json::from_slice::<Value>(&body) {
            Ok(value) => value,
            Err(_) => return bad_request("invalid_json"),
        };
        self.facet_blob_response(value, false).await
    }

    pub(crate) async fn internal_facet_blobs(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/facet/blobs", INTERNAL_FACET_BLOBS_MAX)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value = match serde_json::from_slice::<Value>(&body) {
            Ok(value) => value,
            Err(_) => return bad_request("invalid_json"),
        };
        self.facet_blob_response(value, true).await
    }
}
