//! HMAC-authenticated native facet reads for the web control plane and MCP.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use gitacl_core::{
    AuthenticatedIdentity, FacetStore, RepoPath, RepoSession, RequestTarget, TenantError,
};
use serde_json::{json, Value};

use crate::proxy::{bad_gateway, text, App, BranchState, BranchView, MainPolicySnapshot};
use crate::{INTERNAL_FACET_BLOBS_MAX, INTERNAL_FACET_BLOB_MAX, INTERNAL_FACET_TREE_MAX};

const MAX_RIGHTS_FILE_BYTES: usize = 64 * 1024;
const MAX_BLOB_PATHS: usize = 64;

pub(crate) fn bad_request(message: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header("content-type", "application/json")
        .body(Body::from(json!({"error": message}).to_string()))
        .unwrap()
}

/// What a signed listing request resolved to for its caller.
pub(crate) struct CallerHeads {
    pub(crate) session: RepoSession,
    pub(crate) default_branch: String,
    pub(crate) policy: MainPolicySnapshot,
    pub(crate) views: Vec<BranchView>,
}

pub(crate) fn json_response(value: Value) -> Response<Body> {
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

pub(crate) fn caller(value: &Value) -> Result<AuthenticatedIdentity, &'static str> {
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
        ci_scope: None,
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
    if !gitacl_core::valid_branch(branch) {
        return Err("invalid_branch");
    }
    let identity = caller(value)?;
    Ok((repo_path, branch, identity))
}

fn policy_path(path: &str) -> bool {
    path == ".permissions" || path.ends_with("/.permissions") || path.starts_with(".org/")
}

/// The signed caller supplies only runner names already recorded for this repository.
/// Only a repository admin with all policy files can prove an unknown runner
/// obsolete. Partial callers receive the same non-actionable decision for absent
/// and hidden folders, even when they can guess a runner name.
fn runner_declarations(
    query: &Value,
    workspace: &str,
    head: &str,
    acl: &acl::Acl,
    me: &str,
    visible: &std::collections::BTreeSet<&str>,
    complete: bool,
) -> Response<Body> {
    let invalid = || bad_request("invalid_runner_query");
    let Some(repo) = query["repo_id"]
        .as_str()
        .filter(|s| gitacl_core::is_external_subject(s))
    else {
        return invalid();
    };
    let Some(names) = query["names"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 512)
    else {
        return invalid();
    };
    if query["workspace_id"] != workspace {
        return invalid();
    }
    let missing = if complete && acl.is_admin(me) {
        Value::Null
    } else {
        json!("skip")
    };
    let mut declarations = BTreeMap::new();
    for name in names {
        let Some(name) = name.as_str() else {
            return invalid();
        };
        let canonical = name.strip_prefix("gfct-").unwrap_or(name);
        if !canonical.strip_prefix("ci-").is_some_and(|hash| {
            hash.len() == 24
                && hash
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        }) || declarations.insert(name, missing.clone()).is_some()
        {
            return invalid();
        }
    }
    for (folder, perm) in &acl.perms {
        if folder.is_empty() {
            continue;
        }
        let runner = acl::derive_secret_runner_repo(workspace, repo, folder);
        for name in [&runner, &format!("gfct-{runner}")] {
            if let Some(entry) = declarations.get_mut(name.as_str()) {
                *entry = if acl.dir_role(me, folder) != Some(acl::Role::Admin)
                    || !visible.contains(format!("{folder}/.permissions").as_str())
                {
                    json!("skip")
                } else if perm.folder.inherit || perm.folder.grants.contains_key("@all") {
                    Value::Null
                } else {
                    json!(perm.folder.secrets_ci)
                };
            }
        }
    }
    json_response(json!({"upstream_head":head, "declarations":declarations}))
}

// A partial reader cannot check an agent's whole scope from the visible policy
// files. Validate visible jobs against the full ACL, without returning hidden rules.
fn ci_grants(
    acl: &acl::Acl,
    trigger: &str,
    pushers: &[String],
    files: &BTreeMap<String, String>,
) -> Value {
    use acl::workflow::{
        can_identities_dispatch_job, job_log_scope_folders, parse_workflow, workflow_digest,
        workflow_dir_or_root,
    };
    let mut identities = pushers.to_vec();
    identities.push(trigger.to_owned());
    let mut grants = json!({});
    if identities.iter().any(|name| !acl.users.contains_key(name)) {
        return grants;
    }
    for (path, text) in files {
        let Some(dir) = workflow_dir_or_root(path) else {
            continue;
        };
        let Ok(workflow) = parse_workflow(path, text, dir, acl) else {
            continue;
        };
        for (name, job) in workflow.jobs {
            if !can_identities_dispatch_job(acl, dir, &job, &identities) {
                continue;
            }
            let Some(machine) = acl
                .users
                .get(&job.as_identity)
                .and_then(|u| u.sub.as_deref())
            else {
                continue;
            };
            let scope = job_log_scope_folders(acl, dir, &job);
            // A secret declaration itself must also be in the caller's facet.
            if job
                .secrets_from
                .as_ref()
                .is_some_and(|folder| !files.contains_key(&format!("{folder}/.permissions")))
            {
                continue;
            }
            grants[path][name] = json!({
                "trigger":trigger, "agent":job.as_identity, "machine_id":machine,
                "digest":workflow_digest(&job), "scope":scope, "pushers":pushers,
            });
        }
    }
    grants
}

fn valid_blob_path(path: &str) -> bool {
    path.len() <= 4096
        && path
            .split('/')
            .all(|part| part != ".." && part != "." && !part.is_empty())
}

fn expected_facet_commit(value: &Value, actual: gitacl_core::Oid) -> Option<Response<Body>> {
    let expected = value.get("expected_facet_commit")?;
    let Some(expected) = expected.as_str() else {
        return Some(bad_request("invalid_expected_facet_commit"));
    };
    let Some(expected) = gitacl_core::Oid::from_hex(expected).ok() else {
        return Some(bad_request("invalid_expected_facet_commit"));
    };
    if expected != actual {
        return Some(
            Response::builder()
                .status(StatusCode::CONFLICT)
                .header("content-type", "application/json")
                .header("cache-control", "no-store, private")
                .body(Body::from(
                    json!({
                        "error": "facet_commit_mismatch",
                        "facet_commit": actual.to_hex(),
                    })
                    .to_string(),
                ))
                .unwrap(),
        );
    }
    None
}

fn tree_json(tree: &gitacl_core::FacetTree) -> Vec<Value> {
    tree.entries
        .iter()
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
        let session = RepoSession::native(
            resolution.tenant,
            resolution.upstream,
            self.gw.cfg.upstream_url.clone(),
        );
        Ok((session, identity, branch.to_string()))
    }

    pub(crate) async fn facet_branches_session(
        &self,
        value: &Value,
    ) -> Result<(RepoSession, AuthenticatedIdentity), Response<Body>> {
        let repo_path = value
            .get("repo_path")
            .and_then(Value::as_str)
            .ok_or_else(|| bad_request("invalid_repo_path"))?;
        let identity = caller(value).map_err(bad_request)?;
        let session = self.internal_session(repo_path, &identity).await?;
        Ok((session, identity))
    }

    pub(crate) async fn internal_session(
        &self,
        repo_path: &str,
        identity: &AuthenticatedIdentity,
    ) -> Result<RepoSession, Response<Body>> {
        let repo = RepoPath::parse(repo_path).ok_or_else(|| bad_request("invalid_repo_path"))?;
        let target = RequestTarget {
            host: "internal",
            repo_path: &repo,
        };
        let resolution = self
            .gw
            .tenants
            .resolve(&target, identity)
            .await
            .map_err(|error| match error {
                TenantError::Unknown => not_found(),
                TenantError::Unavailable(_) => text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: service unavailable",
                ),
            })?;
        let session = RepoSession::native(
            resolution.tenant,
            resolution.upstream,
            self.gw.cfg.upstream_url.clone(),
        );
        Ok(session)
    }

    /// The caller's visible branches, resolved from the live default-branch rules. When there is
    /// nothing to list, the error is the final answer: `list` is the name of its empty list.
    pub(crate) async fn caller_heads(
        &self,
        value: &Value,
        list: &str,
    ) -> Result<CallerHeads, Response<Body>> {
        let (session, identity) = self.facet_branches_session(value).await?;
        let default_branch = session.tenant.default_branch().to_string();
        let nothing = |status: &str| {
            json_response(json!({"status": status, "default_branch": default_branch, list: []}))
        };
        let snapshot = match self.gw.policy.branches(&session).await {
            Ok(snapshot) => {
                self.remember_branches(&session, snapshot.clone());
                snapshot
            }
            Err(gitacl_core::RulesError::Unavailable(message))
                if message.contains("default branch missing")
                    || message.contains("default branch is missing") =>
            {
                return Err(nothing("empty_repo"))
            }
            Err(gitacl_core::RulesError::UpstreamDenied(_)) => {
                self.gw.tenants.upstream_denied(&session.tenant).await;
                return Err(bad_gateway());
            }
            Err(_) => {
                return Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: access rules unavailable",
                ))
            }
        };
        if !snapshot.heads.contains_key(&default_branch) {
            return Err(nothing("empty_repo"));
        }
        let Some(policy) = self
            .resolve_main_policy(&session, &identity, &snapshot)
            .await?
        else {
            return Err(nothing("unlisted"));
        };
        if !policy.acl.users.contains_key(&policy.person) {
            return Err(nothing("unlisted"));
        }
        let views = self
            .visible_branch_views_allow_empty(&session, &identity, &snapshot, &policy)
            .await?;
        Ok(CallerHeads {
            session,
            default_branch,
            policy,
            views,
        })
    }

    async fn facet_branches_response(&self, value: Value) -> Response<Body> {
        let CallerHeads {
            default_branch,
            views,
            ..
        } = match self.caller_heads(&value, "branches").await {
            Ok(found) => found,
            Err(response) => return response,
        };
        let mut branches = views
            .into_iter()
            .map(|view| json!({"name": view.branch, "facet_commit": view.tip}))
            .collect::<Vec<_>>();
        branches.sort_by(|left, right| {
            let left_name = left["name"].as_str().unwrap_or_default();
            let right_name = right["name"].as_str().unwrap_or_default();
            (left_name != default_branch, left_name)
                .cmp(&(right_name != default_branch, right_name))
        });
        json_response(json!({
            "status": if branches.is_empty() { "empty" } else { "ok" },
            "default_branch": default_branch,
            "branches": branches,
        }))
    }

    async fn facet_tree_response(&self, value: Value, policy_only: bool) -> Response<Body> {
        let (session, identity, branch) = match if policy_only {
            self.facet_branches_session(&value)
                .await
                .map(|(session, identity)| {
                    let branch = session.tenant.default_branch().to_string();
                    (session, identity, branch)
                })
        } else {
            self.facet_session(&value).await
        } {
            Ok(v) => v,
            Err(response) => return response,
        };
        if policy_only
            && self.gw.identity.name() == "oidc"
            && identity
                .issuer
                .as_deref()
                .is_none_or(|iss| iss.trim().is_empty())
        {
            return text(StatusCode::FORBIDDEN, "git-acl: issuer required");
        }
        if policy_only
            && value
                .get("branch")
                .is_some_and(|b| b.as_str() != Some(&branch))
        {
            return bad_request("invalid_branch");
        }
        let empty_policy = |status: &str| {
            json_response(json!({
                "status":status, "default_branch":branch, "upstream_head":null, "entries":[], "policy_files":{}
            }))
        };
        let include_policy_texts = policy_only
            || value
                .get("include_policy_texts")
                .and_then(Value::as_bool)
                .unwrap_or(true);
        let snapshot = match self.gw.policy.branches(&session).await {
            Ok(snapshot) => {
                self.remember_branches(&session, snapshot.clone());
                snapshot
            }
            Err(gitacl_core::RulesError::Unavailable(message))
                if message.contains("default branch missing")
                    || message.contains("default branch is missing") =>
            {
                if policy_only {
                    return empty_policy("empty_repo");
                }
                return json_response(
                    json!({"status":"empty_repo","me":null,"caller_groups":[],"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
                );
            }
            Err(gitacl_core::RulesError::UpstreamDenied(_)) => {
                self.gw.tenants.upstream_denied(&session.tenant).await;
                return bad_gateway();
            }
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: access rules unavailable",
                )
            }
        };
        let Some(policy) = (match self
            .resolve_main_policy(&session, &identity, &snapshot)
            .await
        {
            Ok(policy) => policy,
            Err(response) => return response,
        }) else {
            if policy_only {
                return empty_policy("unlisted");
            }
            return json_response(
                json!({"status":"unlisted","me":null,"caller_groups":[],"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
            );
        };
        let acl = policy.acl.clone();
        let me = policy.person.clone();
        // `resolve_person` can return a pending derived name for onboarding. It is not a listed
        // directory identity and must receive the same empty, non-disclosing facet as an unknown
        // caller.
        if !acl.users.contains_key(&me) {
            if policy_only {
                return empty_policy("unlisted");
            }
            return json_response(
                json!({"status":"unlisted","me":null,"caller_groups":[],"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
            );
        }
        let state = if branch == session.tenant.default_branch() {
            let Some(head) = snapshot.heads.get(&branch) else {
                if policy_only {
                    return empty_policy("empty_repo");
                }
                return json_response(
                    json!({"status":"empty_repo","me":null,"caller_groups":[],"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
                );
            };
            match self
                .ensure_facet_view_with_policy(&session, &identity, &branch, head, &policy)
                .await
            {
                Ok(v) => v,
                Err(response) => return response,
            }
        } else {
            if self.cached_branch_visibility(&session, &identity, &snapshot, &policy, &branch)
                == Some(false)
            {
                return not_found();
            }
            let Some(head) = snapshot.heads.get(&branch) else {
                return not_found();
            };
            match self
                .ensure_facet_view_with_policy(&session, &identity, &branch, head, &policy)
                .await
            {
                Ok(state) => state,
                Err(_) => {
                    tracing::error!(
                        error_kind = "branch_projection_failed",
                        "ALERT branch projection unavailable"
                    );
                    return not_found();
                }
            }
        };
        let BranchState::Visible(view) = state else {
            if branch != session.tenant.default_branch() {
                return not_found();
            }
            let empty = matches!(state, BranchState::Empty);
            if policy_only {
                // A listed member with no grants must not even learn the upstream tip.
                return empty_policy("unlisted");
            }
            let caller_groups = if empty {
                acl.groups
                    .iter()
                    .filter(|(_, members)| members.contains(&me))
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            return json_response(
                json!({"status": if empty { "empty" } else { "unlisted" }, "me": if empty { json!(me) } else { Value::Null },"caller_groups":caller_groups,"is_repo_admin":false,"facet_commit":null,"entries":[],"policy_files":{},"roles":{},"directory_summary":null}),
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
        if let Some(response) = expected_facet_commit(&value, tip) {
            return response;
        }
        let tree = match self.gw.facets.read_tree(&session.cache_key(), tip).await {
            Ok(v) => v,
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: facet unavailable",
                )
            }
        };
        // Never expand a partial facet to satisfy a complete-policy request.
        let ci_pushers = match value.get("ci_pushers") {
            Some(v) if policy_only => match serde_json::from_value::<Vec<String>>(v.clone()) {
                Ok(names) if names.len() <= 512 => Some(names),
                _ => return bad_request("invalid_ci_pushers"),
            },
            _ => None,
        };
        let complete = policy_only && value["require_complete_policy"] == true;
        let runner_query = value.get("runner_query").filter(|_| policy_only);
        if complete || runner_query.is_some() {
            let Ok(rights) = self
                .gw
                .policy
                .rights_files_at(&session, &policy.main_head)
                .await
            else {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: access rules unavailable",
                );
            };
            let visible: std::collections::BTreeSet<_> = tree
                .entries
                .iter()
                .filter(|entry| !entry.is_dir)
                .map(|entry| entry.path.as_str())
                .collect();
            let all_visible = rights.keys().all(|path| visible.contains(path.as_str()));
            if complete && !all_visible {
                return empty_policy("unlisted");
            }
            if let Some(query) = runner_query {
                return runner_declarations(
                    query,
                    &session.tenant.id,
                    &policy.main_head,
                    &acl,
                    &me,
                    &visible,
                    all_visible,
                );
            }
        }
        let mut policy_files = BTreeMap::new();
        for entry in tree.entries.iter().filter(|entry| {
            branch == session.tenant.default_branch()
                && !entry.is_dir
                && (policy_path(&entry.path)
                    || (ci_pushers.is_some() && acl::workflow::is_workflow_path(&entry.path)))
        }) {
            let Some(blob) = self
                .gw
                .facets
                .read_blob(&session.cache_key(), tip, &entry.path)
                .await
                .ok()
                .flatten()
            else {
                if policy_only {
                    return text(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "git-acl: missing rights file",
                    );
                }
                continue;
            };
            if blob.bytes.len() > MAX_RIGHTS_FILE_BYTES {
                if branch != session.tenant.default_branch() {
                    continue;
                }
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: rights file too large",
                );
            }
            let Ok(text_value) = String::from_utf8(blob.bytes) else {
                if branch != session.tenant.default_branch() {
                    continue;
                }
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: invalid rights file",
                );
            };
            policy_files.insert(entry.path.clone(), text_value);
        }
        if policy_only {
            let mut response = json!({
                "status":"ok","default_branch":branch,"upstream_head":policy.main_head,
                "entries":tree_json(&tree),"policy_files":policy_files
            });
            if let Some(pushers) = ci_pushers {
                response["ci_jobs"] = ci_grants(&acl, &me, &pushers, &policy_files);
            }
            return json_response(response);
        }
        let is_repo_admin = acl.is_admin(&me);
        let caller_groups = acl
            .groups
            .iter()
            .filter(|(_, members)| members.contains(&me))
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let mut roles = BTreeMap::new();
        let mut folder_admin_dirs = Vec::new();
        if let Some(role) = acl.dir_role(&me, "") {
            roles.insert("".to_string(), format!("{role:?}").to_lowercase());
        }
        for entry in &tree.entries {
            let role = if entry.is_dir {
                acl.dir_role(&me, &entry.path)
            } else {
                acl.file_role(&me, &entry.path)
            };
            if role == Some(acl::Role::Admin) && entry.is_dir {
                folder_admin_dirs.push(entry.path.clone());
            }
            if let Some(role) = role {
                roles.insert(entry.path.clone(), format!("{role:?}").to_lowercase());
            }
        }
        if !include_policy_texts {
            policy_files.clear();
        }
        let folder_admin = !folder_admin_dirs.is_empty();
        let hidden_parent_dirs = if is_repo_admin {
            Vec::new()
        } else {
            folder_admin_dirs
                .iter()
                .filter(|dir| {
                    let mut current = dir.as_str();
                    loop {
                        let Some(parent) = current.rsplit_once('/').map(|(p, _)| p).or({
                            if current.is_empty() {
                                None
                            } else {
                                Some("")
                            }
                        }) else {
                            break false;
                        };
                        let Some(perm) = acl.perms.get(parent) else {
                            if parent.is_empty() {
                                break false;
                            }
                            current = parent;
                            continue;
                        };
                        let permissions_path = if parent.is_empty() {
                            ".permissions".to_string()
                        } else {
                            format!("{parent}/.permissions")
                        };
                        if acl.file_role(&me, &permissions_path).is_none()
                            && !perm.folder.grants.is_empty()
                        {
                            break true;
                        }
                        if !perm.folder.inherit {
                            break false;
                        }
                        if parent.is_empty() {
                            break false;
                        }
                        current = parent;
                    }
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let directory_summary = (is_repo_admin || folder_admin).then(|| json!({
            "people": acl.users.iter().filter(|(_, entry)| entry.kind == acl::IdentityKind::User).map(|(name, _)| name).cloned().collect::<Vec<_>>(),
            "services": acl.users.iter().filter(|(_, entry)| entry.kind == acl::IdentityKind::Service).map(|(name, _)| name).cloned().collect::<Vec<_>>(),
            "groups": std::iter::once("@all".to_string()).chain(acl.groups.keys().filter(|name| name.as_str() != "all").map(|name| format!("@{name}"))).collect::<Vec<_>>(),
            "hidden_parent_dirs": hidden_parent_dirs,
        }));
        json_response(
            json!({"status":"ok","me":me,"caller_groups":caller_groups,"is_repo_admin":is_repo_admin,"facet_commit":tip.to_hex(),"entries":tree_json(&tree),"policy_files":policy_files,"roles":roles,"directory_summary":directory_summary}),
        )
    }

    async fn facet_blob_response(&self, value: Value, many: bool) -> Response<Body> {
        let (session, identity, branch) = match self.facet_session(&value).await {
            Ok(v) => v,
            Err(response) => return response,
        };
        let snapshot = match self.gw.policy.branches(&session).await {
            Ok(snapshot) => {
                self.remember_branches(&session, snapshot.clone());
                snapshot
            }
            Err(gitacl_core::RulesError::Unavailable(message))
                if message.contains("default branch missing") =>
            {
                return not_found()
            }
            Err(gitacl_core::RulesError::UpstreamDenied(_)) => {
                self.gw.tenants.upstream_denied(&session.tenant).await;
                return bad_gateway();
            }
            Err(_) => {
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: access rules unavailable",
                )
            }
        };
        let Some(policy) = (match self
            .resolve_main_policy(&session, &identity, &snapshot)
            .await
        {
            Ok(policy) => policy,
            Err(response) => return response,
        }) else {
            return not_found();
        };
        let state = if branch == session.tenant.default_branch() {
            let Some(head) = snapshot.heads.get(&branch) else {
                return not_found();
            };
            match self
                .ensure_facet_view_with_policy(&session, &identity, &branch, head, &policy)
                .await
            {
                Ok(state) => state,
                Err(response) => return response,
            }
        } else {
            if self.cached_branch_visibility(&session, &identity, &snapshot, &policy, &branch)
                == Some(false)
            {
                return not_found();
            }
            let Some(head) = snapshot.heads.get(&branch) else {
                return not_found();
            };
            match self
                .ensure_facet_view_with_policy(&session, &identity, &branch, head, &policy)
                .await
            {
                Ok(state) => state,
                Err(_) => {
                    tracing::error!(
                        error_kind = "branch_projection_failed",
                        "ALERT branch projection unavailable"
                    );
                    return not_found();
                }
            }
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
            || paths.iter().any(|path| !valid_blob_path(path))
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
        if let Some(response) = expected_facet_commit(&value, tip) {
            return response;
        }
        let mut blobs = serde_json::Map::new();
        for path in paths {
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
        self.facet_tree_response(value, false).await
    }

    /// Immutable caller-scoped policy snapshot used by the web control plane. The upstream head
    /// is returned alongside the projected tree so callers can bind review and writes to one CAS.
    pub(crate) async fn internal_facet_policy(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/facet/policy", INTERNAL_FACET_TREE_MAX)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        match serde_json::from_slice(&body) {
            Ok(value) => self.facet_tree_response(value, true).await,
            Err(_) => bad_request("invalid_json"),
        }
    }

    pub(crate) async fn internal_facet_service_account(
        &self,
        request: Request<Body>,
    ) -> Response<Body> {
        let body = match self
            .verify_internal_request(
                request,
                "/internal/facet/service-account",
                INTERNAL_FACET_TREE_MAX,
            )
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => return bad_request("invalid_json"),
        };
        let Some(repo_path) = value.get("repo_path").and_then(Value::as_str) else {
            return bad_request("invalid_repo_path");
        };
        let Some(machine_id) = value.get("machine_id").and_then(Value::as_str) else {
            return bad_request("invalid_machine_id");
        };
        if value.get("branch").is_some_and(|branch| {
            branch
                .as_str()
                .is_none_or(|branch| !gitacl_core::valid_branch(branch))
        }) {
            return bad_request("invalid_branch");
        }
        if !gitacl_core::is_external_subject(machine_id) || !machine_id.starts_with("mch_") {
            return bad_request("invalid_machine_id");
        }
        let identity = AuthenticatedIdentity {
            person: "member".to_string(),
            external_subject: machine_id.to_string(),
            issuer: None,
            email: None,
            machine: true,
            secret_id: None,
            ci_scope: None,
        };
        let unavailable = || {
            text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl: access rules unavailable",
            )
        };
        let session = match self.internal_session(repo_path, &identity).await {
            Ok(session) => session,
            Err(response) => return response,
        };
        let branch = session.tenant.default_branch();
        if value
            .get("branch")
            .is_some_and(|b| b.as_str() != Some(branch))
        {
            return bad_request("invalid_branch");
        }
        let snapshot = match self.gw.policy.branches(&session).await {
            Ok(snapshot) => snapshot,
            Err(gitacl_core::RulesError::UpstreamDenied(_)) => {
                self.gw.tenants.upstream_denied(&session.tenant).await;
                return bad_gateway();
            }
            Err(_) => return unavailable(),
        };
        let Some(head) = snapshot.default_head(branch) else {
            return unavailable();
        };
        let Ok(acl) = self.gw.policy.rules_at(&session, head).await else {
            return unavailable();
        };
        let declared = acl.users.values().any(|entry| {
            entry.kind == acl::IdentityKind::Service && entry.sub.as_deref() == Some(machine_id)
        });
        json_response(json!({"declared":declared,"upstream_head":head}))
    }

    pub(crate) async fn internal_facet_branches(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/facet/branches", INTERNAL_FACET_TREE_MAX)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value = match serde_json::from_slice::<Value>(&body) {
            Ok(value) => value,
            Err(_) => return bad_request("invalid_json"),
        };
        self.facet_branches_response(value).await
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_paths_include_org_metadata() {
        assert!(policy_path(".permissions"));
        assert!(policy_path("eng/.permissions"));
        assert!(policy_path(".org/identities.yaml"));
        assert!(policy_path(".org/groups/eng.yaml"));
        assert!(!policy_path("eng/readme.md"));
    }

    #[test]
    fn blob_paths_reject_traversal_and_empty_segments() {
        for path in [
            "../secret.md",
            "./README.md",
            "eng//doc.md",
            "eng/./doc.md",
            "eng/../secret.md",
            "",
        ] {
            assert!(!valid_blob_path(path), "{path}");
        }
        assert!(valid_blob_path("eng/doc.md"));
        assert!(valid_blob_path(".org/identities.yaml"));
    }

    #[test]
    fn tree_json_keeps_materialized_org_entries() {
        let tree = gitacl_core::FacetTree {
            entries: vec![gitacl_core::FacetTreeEntry {
                path: ".org/identities.yaml".to_string(),
                is_dir: false,
                size: Some(12),
                sha: None,
            }],
        };
        assert_eq!(tree_json(&tree)[0]["path"], ".org/identities.yaml");
    }
}
