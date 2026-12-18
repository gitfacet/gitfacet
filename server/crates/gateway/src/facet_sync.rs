//! Outbound sync. The network-facing Git process can only see the isolated graph.
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use axum::body::Body;
use axum::http::{Response, StatusCode};
use gitacl_core::{
    gitcmd::{self, git_command, Input},
    AuthenticatedIdentity, FacetStore, IdentityProvider, Oid, PolicyStore, RepoPath, RepoSession,
    RequestTarget, Secret, Sha256, TenantResolver,
};
use gitfacet_engine::refs;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::proxy::{no_store, text, unavailable, App, BranchState};

#[derive(Debug, PartialEq, Eq)]
pub enum SyncAction {
    NoOp,
    FastForward,
    RotateRepo,
}

pub fn plan_sync_action(
    previous_filter_hash: Option<&str>,
    current_filter_hash: &str,
    previous_tip: Option<&str>,
    current_tip: &str,
) -> SyncAction {
    if previous_filter_hash.is_some_and(|hash| hash != current_filter_hash) {
        SyncAction::RotateRepo
    } else if previous_filter_hash.is_some() && previous_tip == Some(current_tip) {
        SyncAction::NoOp
    } else {
        SyncAction::FastForward
    }
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub pack_bytes: u64,
    pub objects: u32,
    pub blob_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            pack_bytes: 64 << 20,
            objects: 50_000,
            blob_bytes: 32 << 20,
        }
    }
}

pub struct IsolatedFacet {
    repo: TempDir,
    branch: String,
    tip: Oid,
    pub pack_bytes: u64,
    pub objects: u32,
    pub max_blob_bytes: u64,
}

impl IsolatedFacet {
    pub fn path(&self) -> &Path {
        self.repo.path()
    }
}

/// Pin the exact namespaced ref to the expected view. Only its commit goes on stdin.
/// Spool at most limit + 1 bytes, even if the source is much larger than the limit.
pub async fn export_facet_to_isolated_bare(
    facets: &Path,
    hash: &Sha256,
    branch: &str,
    tip: Oid,
    limits: Limits,
) -> Result<IsolatedFacet> {
    ensure!(gitacl_core::valid_branch(branch), "invalid branch");
    let source = refs::branch_ref(hash, branch);
    let actual = gitcmd::run(
        git_command(facets, None).args(["show-ref", "--verify", "--hash", &source]),
        Input::None,
    )
    .await?;
    ensure!(actual == format!("{tip}\n").as_bytes(), "facet changed");

    let repo = tempfile::tempdir()?;
    let dir = repo.path();
    gitcmd::run(
        git_command(dir, None).args(["init", "--bare", "--quiet", "--template="]),
        Input::None,
    )
    .await?;
    let pack_path = dir.join("export.pack");
    let mut pack = tokio::fs::File::create(&pack_path).await?;
    let mut child = git_command(facets, None)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(["pack-objects", "--revs", "--stdout", "-q"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut guard = gitcmd::ProcessGroupGuard::new(child.id());
    let (pack_bytes, objects) = tokio::time::timeout(gitcmd::timeout(), async {
        child
            .stdin
            .take()
            .context("missing stdin")?
            .write_all(format!("{tip}\n").as_bytes())
            .await?;
        let mut stdout = child.stdout.take().context("missing stdout")?;
        let mut header = [0; 12];
        stdout.read_exact(&mut header).await?;
        ensure!(&header[..4] == b"PACK", "invalid pack");
        let objects = u32::from_be_bytes(header[8..].try_into()?);
        ensure!(objects <= limits.objects, "object count exceeds limit");
        pack.write_all(&header).await?;
        let mut bounded = stdout.take(limits.pack_bytes.saturating_sub(12) + 1);
        let size = 12 + tokio::io::copy(&mut bounded, &mut pack).await?;
        ensure!(size <= limits.pack_bytes, "pack exceeds limit");
        pack.flush().await?;
        let status = child.wait().await?;
        guard.disarm();
        ensure!(status.success(), "facet pack failed");
        Ok::<_, anyhow::Error>((size, objects))
    })
    .await??;
    drop(pack);
    gitcmd::run(
        git_command(dir, None).args(["index-pack", "--stdin", "--strict"]),
        Input::File(std::fs::File::open(&pack_path)?),
    )
    .await?;
    tokio::fs::remove_file(pack_path).await?;
    let sizes = gitcmd::run(
        git_command(dir, None).args([
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objecttype) %(objectsize)",
        ]),
        Input::None,
    )
    .await?;
    let mut max_blob_bytes = 0;
    for line in std::str::from_utf8(&sizes)?.lines() {
        if let Some(size) = line.strip_prefix("blob ") {
            max_blob_bytes = max_blob_bytes.max(size.parse::<u64>()?);
        }
    }
    ensure!(max_blob_bytes <= limits.blob_bytes, "blob exceeds limit");
    gitcmd::run(
        git_command(dir, None).args(["update-ref", &format!("refs/heads/{branch}"), &tip.to_hex()]),
        Input::None,
    )
    .await?;
    Ok(IsolatedFacet {
        repo,
        branch: branch.into(),
        tip,
        pack_bytes,
        objects,
        max_blob_bytes,
    })
}

// Never include arbitrary server output, even after removing recognizable credentials.
fn redacted_push_error(stderr: &[u8], token: &Secret) -> anyhow::Error {
    let safe = gitacl_core::mask_credentials(
        &String::from_utf8_lossy(stderr).replace(token.expose(), "***"),
    );
    if safe.contains("non-fast-forward") || safe.contains("fetch first") {
        anyhow::anyhow!("facet destination diverged")
    } else {
        anyhow::anyhow!("facet push failed")
    }
}

/// The HTTP handler only permits the Cloudflare origin. File remotes are for local exports.
pub async fn push_isolated_facet(
    facet: &IsolatedFacet,
    remote: &str,
    token: &Secret,
) -> Result<()> {
    let file = remote.starts_with("file:///");
    ensure!(
        file || remote.starts_with("https://"),
        "invalid destination"
    );
    ensure!(
        !token.expose().is_empty() && token.expose().bytes().all(|b| b.is_ascii_graphic()),
        "invalid token"
    );
    let bearer = Secret::new(format!("Bearer {}", token.expose()));
    let mut cmd = git_command(facet.path(), (!file).then_some(&bearer));
    cmd.env("GIT_ALLOW_PROTOCOL", if file { "file" } else { "https" });
    let head = format!("refs/heads/{}", facet.branch);
    let out = gitcmd::output(
        cmd.args([
            "push",
            "--quiet",
            "--no-follow-tags",
            "--",
            remote,
            &format!("{head}:{head}"),
        ]),
        Input::None,
    )
    .await?;
    if !out.status.success() {
        return Err(redacted_push_error(&out.stderr, token));
    }
    Ok(())
}

fn destination(url: &str) -> bool {
    let Some((account, path)) = url
        .strip_prefix("https://")
        .and_then(|s| s.split_once(".artifacts.cloudflare.net/git/"))
    else {
        return false;
    };
    let Some((namespace, repo)) = path.strip_suffix(".git").and_then(|s| s.split_once('/')) else {
        return false;
    };
    account.len() == 32
        && account.bytes().all(|b| b.is_ascii_hexdigit())
        && [namespace, repo].iter().all(|s| {
            s.starts_with(|c: char| c.is_ascii_alphanumeric())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    pub(crate) async fn internal_facet_push(&self, body: &[u8]) -> Response<Body> {
        let Ok(payload) = serde_json::from_slice::<Value>(body) else {
            return text(StatusCode::BAD_REQUEST, "invalid request");
        };
        match tokio::time::timeout(Duration::from_secs(90), self.sync_facet(&payload)).await {
            Ok(Ok(reply)) => no_store(
                Response::builder()
                    .header("Content-Type", "application/json")
                    .body(Body::from(reply.to_string()))
                    .expect("valid response"),
            ),
            Ok(Err(response)) => response,
            Err(_) => unavailable(),
        }
    }

    async fn sync_facet(&self, payload: &Value) -> Result<Value, Response<Body>> {
        let invalid = || text(StatusCode::BAD_REQUEST, "invalid sync request");
        let changed = || text(StatusCode::CONFLICT, "facet changed");
        let field = |key: &str| {
            payload[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(invalid)
        };
        let repo = RepoPath::parse(field("repo")?).ok_or_else(invalid)?;
        let name = field("service_account_name")?;
        let machine = field("machine_id")?;
        if !name.starts_with("agent-")
            || !machine
                .strip_prefix("mch_")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Err(invalid());
        }
        // Never allow issuerless (development) name resolution for a machine.
        let identity = AuthenticatedIdentity {
            person: "machine".into(),
            external_subject: machine.into(),
            issuer: Some(field("issuer")?.into()),
            email: None,
            machine: true,
            secret_id: None,
        };
        let target = RequestTarget {
            host: "",
            repo_path: &repo,
        };
        let resolution = self
            .gw
            .tenants
            .resolve(&target, &identity)
            .await
            .map_err(|_| unavailable())?;
        if resolution.tenant.id != field("tenant_id")?
            || resolution.tenant.default_branch() != "main"
        {
            return Err(text(StatusCode::NOT_FOUND, "not found"));
        }
        let session = RepoSession::native(
            resolution.tenant,
            resolution.upstream,
            self.gw.cfg.upstream_url.clone(),
        );
        let head = self.current_head(&session).await?;
        let state = self
            .ensure_facet_view(&session, &identity, "main", &head)
            .await?;
        let view = match state {
            BranchState::Visible(view) if view.person == name => view,
            _ => return Ok(json!({"revoked": true})),
        };
        let snapshot = json!({"filter_hash":view.filter, "facet_tip":view.tip, "main_head":head});
        match field("operation")? {
            "inspect" => {
                let action = plan_sync_action(
                    payload["previous_filter_hash"].as_str(),
                    &view.filter,
                    payload["previous_tip"].as_str(),
                    &view.tip,
                );
                Ok(json!({"snapshot":snapshot, "action":match action {
                    SyncAction::RotateRepo => "rotate", SyncAction::FastForward => "push", SyncAction::NoOp => "noop"
                }}))
            }
            "push" => {
                if payload["snapshot"] != snapshot {
                    return Err(changed());
                }
                let remote = field("remote")?;
                if !destination(remote) {
                    return Err(invalid());
                }
                let token = Secret::new(field("token")?);
                let key = session.cache_key();
                let _guard = self
                    .gw
                    .facets
                    .acquire_reader_guard(&key)
                    .await
                    .map_err(|_| unavailable())?;
                let facets = self
                    .gw
                    .facets
                    .facets_repo_path(&key)
                    .await
                    .map_err(|_| unavailable())?;
                let hash = Sha256::from_hex(&view.filter).map_err(|_| unavailable())?;
                let tip = Oid::from_hex(&view.tip).map_err(|_| unavailable())?;
                let export =
                    export_facet_to_isolated_bare(&facets, &hash, "main", tip, Limits::default())
                        .await
                        .map_err(|_| unavailable())?;
                // Serialize the final upstream check and publication with local ACL writes.
                // Bypass the shared head check after a potentially expensive export.
                let _lock = self.gw.policy.push_lock(&session).lock_owned().await;
                if self
                    .gw
                    .policy
                    .head_only(&session)
                    .await
                    .map_err(|_| unavailable())?
                    != head
                {
                    return Err(changed());
                }
                push_isolated_facet(&export, remote, &token)
                    .await
                    .map_err(|_| unavailable())?;
                Ok(json!({"snapshot":snapshot, "pushed":export.tip.to_hex()}))
            }
            _ => Err(invalid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cloudflare_git_origin_can_receive_the_bearer() {
        let base = format!("https://{}.artifacts.cloudflare.net/git", "a".repeat(32));
        assert!(destination(&format!("{base}/default/ci-g1.git")));
        for url in [
            "file:///tmp/test.git".to_owned(),
            format!("{base}/../ci.git"),
            format!("{base}/default/ci.git?x=.git"),
            format!("{base}@example.test/git/default/ci.git"),
            format!("{base}/default/ci/extra.git"),
        ] {
            assert!(!destination(&url));
        }
    }

    #[test]
    fn provider_stderr_is_never_returned() {
        let token = Secret::new("FAKE_BEARER_SECRET");
        let err = redacted_push_error(
            b"Authorization: Bearer FAKE_BEARER_SECRET\nFAKE_BEARER_SECRET",
            &token,
        );
        assert_eq!(err.to_string(), "facet push failed");
    }
}
