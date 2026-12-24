//! HTTP integration tests for the HMAC-authenticated repository control-plane routes.
//!
//! The shared fixture is the real bare-upstream fixture used by the facet API tests. Including it
//! keeps these tests on the same in-process Smart HTTP upstream and policy store, so the routes are
//! exercised through their complete network and Git paths.

mod shared {
    include!("facet_read_tests.rs");
    use gitacl_core::RepoSession;

    impl Fixture {
        pub fn push_files(&self, files: &[(&str, &str)]) -> String {
            let seed = self._root.path().join("seed");
            if !seed.exists() {
                git(self._root.path(), &["init", "-q", "-b", "main", "seed"]);
            }
            let head = commit_files(&seed, files, "Add test files");
            git(&seed, &["push", "../upstream.git", "main"]);
            head
        }

        pub fn saturate_push_pool(&self) -> impl Sized {
            let key = TenantContext {
                id: "default".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            }
            .cache_key();
            std::iter::from_fn(|| self.app.limits.try_push_for_repo(key.as_str()))
                .collect::<Vec<_>>()
        }
        pub fn exhaust_rate(&self) {
            for _ in 0..self.app.limits.cfg.pushes_per_minute {
                self.app.limits.allow_push("default\0\0user_alice").unwrap();
            }
        }
        /// Commits `path` as a symbolic link to `target` and pushes it upstream.
        pub fn push_link(&self, path: &str, target: &str) -> String {
            let seed = self._root.path().join("seed");
            std::os::unix::fs::symlink(target, seed.join(path)).unwrap();
            git(&seed, &["add", "--", path]);
            self.push_files(&[("unrelated.txt", "text")])
        }
        /// Makes the upstream answer every write with an explicit refusal.
        pub fn protect_upstream(&self) {
            use std::os::unix::fs::PermissionsExt;
            let hook = self._root.path().join("upstream.git/hooks/pre-receive");
            std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
            std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        /// Raw object of the commit `main` points to, without its tree and parent lines.
        pub fn upstream_commit(&self) -> String {
            let raw = git(
                &self._root.path().join("upstream.git"),
                &["cat-file", "commit", "main"],
            );
            raw[raw.find("author ").unwrap()..].to_owned()
        }
        pub fn free_write_permits(&self) -> usize {
            self.app.limits.available_pushes()
        }
        /// The lock every write to the repository takes.
        pub fn write_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
            let tenant = TenantContext {
                id: "default".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            };
            let base = self.app.gw.cfg.upstream_url.clone();
            let session = RepoSession::native(tenant, UpstreamAccess::default(), base);
            self.app.gw.policy.push_lock(&session)
        }
        pub fn deny_upstream(&self) {
            std::fs::write(self._root.path().join("upstream.git/deny"), "").unwrap();
        }
        pub fn notifications(&self) -> Vec<Value> {
            self.app.gw.tenants.0.lock().unwrap().clone()
        }
        pub fn upstream_head(&self) -> String {
            git(
                &self._root.path().join("upstream.git"),
                &["rev-parse", "main"],
            )
        }

        pub fn clone_as(&self, user: &str) -> PathBuf {
            let url = format!("http://{user}:pw@{}/org/repo.git", self.address);
            git(self._root.path(), &["clone", "-q", &url, user]);
            self._root.path().join(user)
        }

        pub async fn lock_projection(&self) -> PathBuf {
            let repo = TenantContext {
                id: "default".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            }
            .cache_key();
            let keys = self.facets.registered_facets(&repo).await.unwrap();
            assert_eq!(keys.len(), 1);
            let dir = self.facets.facets_repo_path(&repo).await.unwrap();
            let lock = dir.join(format!(
                "refs/facets-meta/{}/upstream/main.lock",
                keys[0].0.filter_hash
            ));
            std::fs::write(&lock, "").unwrap();
            lock
        }
    }
}

#[path = "support/log_capture.rs"]
mod log_capture;

use axum::http::StatusCode;
use serde_json::{json, Value};
use shared::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_and_service_account_routes_return_scoped_snapshots() {
    let fixture = start_fixture(false).await;
    let (status, policy) = post_signed(
        fixture.address,
        "/internal/facet/policy",
        json!({
            "repo_path": "org/repo",
            "caller": caller("alice")
        }),
        "internal-policy-0001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(policy["status"], "ok");
    assert_eq!(policy["upstream_head"], fixture.head);
    assert_eq!(policy["default_branch"], "main");
    assert!(policy["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == "README.md"));
    assert_eq!(
        policy["policy_files"][".permissions"],
        "version: 2\ngrants:\n  alice: admin\n  carol: read\n"
    );

    let (status, declared) = post_signed(
        fixture.address,
        "/internal/facet/service-account",
        json!({ "repo_path": "org/repo", "machine_id": "mch_build" }),
        "internal-service-0001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(declared["declared"], true);
    assert_eq!(declared["upstream_head"], fixture.head);

    let (status, undeclared) = post_signed(
        fixture.address,
        "/internal/facet/service-account",
        json!({ "repo_path": "org/repo", "machine_id": "mch_missing" }),
        "internal-service-0002",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(undeclared["declared"], false);
    assert_eq!(undeclared["upstream_head"], fixture.head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repository_commit_enforces_acl_and_upstream_cas() {
    let fixture = start_fixture(false).await;
    let payload = |expected: &str, who: &str, path: &str, text: &str| {
        json!({
            "repo_path": "org/repo",
            "branch": "main",
            "caller": caller(who),
            "expected_upstream_head": expected,
            "files": [{ "path": path, "text": text }],
            "message": "test gateway commit"
        })
    };
    let (status, success) = post_signed(
        fixture.address,
        "/internal/repo/commit",
        payload(&fixture.head, "alice", "README.md", "# Updated\n"),
        "internal-commit-0001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let new_head = success["sha"].as_str().unwrap().to_owned();
    assert_eq!(new_head.len(), 40);

    let (status, conflict) = post_signed(
        fixture.address,
        "/internal/repo/commit",
        payload(&fixture.head, "alice", "README.md", "# Updated\n"),
        "internal-commit-0002",
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["raw"], "git-acl: upstream head changed\n");

    let (status, denied) = post_signed(
        fixture.address,
        "/internal/repo/commit",
        payload(&new_head, "bob", "eng/doc.md", "# Bob changed\n"),
        "internal-commit-0003",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denied["error"], "push_refused");
    assert!(denied["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|line| line.as_str().unwrap().contains("eng/doc.md")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_repository_bootstrap_is_atomic() {
    let fixture = start_fixture(true).await;
    let (status, inspected) = post_signed(
        fixture.address,
        "/internal/repo/bootstrap",
        json!({ "operation": "inspect", "repo_path": "org/repo", "branch": "main" }),
        "internal-bootstrap-0001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inspected["head"], Value::Null);
    assert!(inspected.get("entries").is_none());

    let files = vec![
        json!({ "path": ".org/identities.yaml", "text": "version: 3\nidentities: {}\n" }),
        json!({ "path": ".permissions", "text": "version: 2\ngrants: {}\n" }),
    ];
    let (status, committed) = post_signed(
        fixture.address,
        "/internal/repo/bootstrap",
        json!({
            "operation": "commit",
            "repo_path": "org/repo",
            "branch": "main",
            "expected_upstream_head": null,
            "files": files,
            "message": "bootstrap repository"
        }),
        "internal-bootstrap-0002",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(committed["sha"].as_str().unwrap().len(), 40);

    let (status, raced) = post_signed(
        fixture.address,
        "/internal/repo/bootstrap",
        json!({
            "operation": "commit",
            "repo_path": "org/repo",
            "branch": "main",
            "expected_upstream_head": null,
            "files": [{ "path": "README.md", "text": "late" }],
            "message": "second bootstrap"
        }),
        "internal-bootstrap-0003",
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(raced["raw"], "git-acl: upstream head changed\n");
}

async fn policy_for(f: &Fixture, user: &str, nonce: &str) -> (StatusCode, Value) {
    post_signed(
        f.address,
        "/internal/facet/policy",
        json!({
            "repo_path":"org/repo", "caller":caller(user)
        }),
        nonce,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_hides_the_head_from_members_without_grants() {
    let f = start_fixture(false).await;
    let denied = policy_for(&f, "eve", "no-grants-policy-01").await;
    assert_eq!(
        denied,
        (
            StatusCode::OK,
            json!({
                "status":"unlisted", "default_branch":"main", "upstream_head":null,
                "entries":[], "policy_files":{}
            })
        )
    );
    assert_eq!(denied, policy_for(&f, "mallory", "unknown-policy-01").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn policy_scopes_partial_members_and_hides_missing_paths_identically() {
    let f = start_fixture(false).await;
    let (status, policy) = policy_for(&f, "bob", "partial-policy-01").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(policy["status"], "ok");
    assert_eq!(policy["upstream_head"], f.head);
    let paths = policy["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(paths.contains(&"eng/doc.md"));
    assert!(
        paths.iter().all(|p| *p == "eng" || p.starts_with("eng/")),
        "{paths:?}"
    );
    let files = policy["policy_files"].as_object().unwrap();
    assert!(files.keys().all(|p| p == "eng/.permissions"));
    for (hidden, absent) in [
        ("secret/.permissions", "absent/.permissions"),
        (".org/identities.yaml", ".org/missing.yaml"),
    ] {
        assert_eq!(files.get(hidden), files.get(absent));
        assert_eq!(paths.contains(&hidden), paths.contains(&absent));
    }
    // Policy is a snapshot, not a path lookup. Verify the associated blob
    // endpoint also returns identical HTTP status and body for the two paths.
    let lookup = |path: &str, nonce| {
        post_signed(
            f.address,
            "/internal/facet/blob",
            json!({"repo_path":"org/repo","branch":"main","caller":caller("bob"),"path":path}),
            nonce,
        )
    };
    let hidden = lookup("secret/.permissions", "policy-hidden-blob").await;
    assert_eq!(hidden.0, StatusCode::NOT_FOUND);
    assert_eq!(
        hidden,
        lookup("absent/.permissions", "policy-absent-blob").await
    );
    let complete = post_signed(
        f.address,
        "/internal/facet/policy",
        json!({
            "repo_path":"org/repo", "caller":caller("bob"), "require_complete_policy":true
        }),
        "partial-policy-02",
    )
    .await;
    assert_eq!(
        complete,
        policy_for(&f, "mallory", "partial-policy-03").await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_refuses_configured_head_even_with_an_exact_lease() {
    let f = start_fixture(false).await;
    let (status, _) = post_signed(
        f.address,
        "/internal/repo/bootstrap",
        json!({
            "operation":"commit", "repo_path":"org/repo", "branch":"main", "caller":caller("eve"),
            "expected_upstream_head": f.head, "message":"bootstrap",
            "files":[{"path":".permissions","text":"version: 2\ngrants:\n  eve: admin\n"}]
        }),
        "configured-bootstrap-01",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(f.upstream_head(), f.head);
}

async fn revoke_carol(f: &Fixture) -> (StatusCode, Value) {
    post_signed(
        f.address,
        "/internal/repo/commit",
        json!({
            "repo_path":"org/repo", "branch":"main", "caller":caller("alice"),
            "expected_upstream_head": f.head, "message":"Revoke Carol",
            "files":[{"path":".permissions","text":"version: 2\ngrants:\n  alice: admin\n"}]
        }),
        "web-revoke-carol-01",
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_save_reprojects_authorized_clones_and_revokes_removed_grants() {
    let f = start_fixture(false).await;
    for user in ["bob", "carol"] {
        let (_, before) = policy_for(&f, user, &format!("before-revoke-{user}")).await;
        assert_eq!(before["status"], "ok");
    }
    let (status, result) = revoke_carol(&f).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let clone = f.clone_as("bob");
    assert!(clone.join("eng/doc.md").exists());
    assert!(!clone.join("secret").exists());
    let after = policy_for(&f, "carol", "after-revoke-carol").await;
    assert_eq!(
        after,
        policy_for(&f, "mallory", "after-revoke-mallory").await
    );
    let denied = reqwest::Client::new()
        .get(format!(
            "http://{}/org/repo.git/info/refs?service=git-upload-pack",
            f.address
        ))
        .basic_auth("carol", Some("pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_web_projection_keeps_the_branch_fenced() {
    let f = start_fixture(false).await;
    assert_eq!(
        policy_for(&f, "bob", "before-lock-policy").await.0,
        StatusCode::OK
    );
    let lock = f.lock_projection().await;
    let (status, published) = revoke_carol(&f).await;
    std::fs::remove_file(lock).unwrap();
    assert_ne!(f.upstream_head(), f.head);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(published["sha"], f.upstream_head());
    assert_eq!(f.notifications().len(), 1);
    assert_eq!(f.notifications()[0]["permissions_changed"], true);
    assert_eq!(f.notifications()[0]["head_sha"], published["sha"]);
    assert_eq!(
        policy_for(&f, "bob", "after-lock-policy").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bootstrap_checks_each_policy_kind_and_allows_plain_repositories() {
    for path in [
        ".org/identities.yaml",
        ".org/users.yaml",
        ".org/groups/team.yml",
        "nested/.permissions",
        "README.md",
    ] {
        let f = start_fixture(true).await;
        let head = f.push_files(&[(path, "pre-existing")]);
        let (status, response) = post_signed(
            f.address,
            "/internal/repo/bootstrap",
            json!({
                "operation":"commit", "repo_path":"org/repo", "branch":"main",
                "expected_upstream_head":head, "message":"initialize",
                "files":[{"path":".permissions","text":"version: 2\ngrants: {}\n"},
                         {"path":".org/identities.yaml","text":"version: 3\nidentities: {}\n"}]
            }),
            "bootstrap-legacy-01",
        )
        .await;
        if path == "README.md" {
            assert_eq!(status, StatusCode::OK, "{response}");
            assert_ne!(f.upstream_head(), head);
        } else {
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {response}");
            assert_eq!(f.upstream_head(), head);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ci_policy_requires_visibility_of_all_declarations() {
    let f = start_fixture(false).await;
    let path = "secret/.gitfacet/ci.yaml";
    let head = f.push_files(&[(path, "version: 1\n")]);
    for user in ["alice", "bob"] {
        let (status, snapshot) = post_signed(
            f.address,
            "/internal/facet/policy",
            json!({
                "repo_path":"org/repo", "caller":caller(user), "require_complete_policy":true
            }),
            &format!("ci-policy-test-{user}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        if user == "alice" {
            assert_eq!(snapshot["upstream_head"], head);
            assert!(snapshot["policy_files"].get(path).is_none());
        } else {
            assert_eq!(snapshot["status"], "unlisted");
            assert!(snapshot["upstream_head"].is_null());
            assert_eq!(snapshot["policy_files"], json!({}));
            assert_eq!(snapshot["entries"], json!([]));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ci_policy_checks_job_scope_without_disclosing_hidden_declarations() {
    let f = start_fixture(false).await;
    let path = "eng/.gitfacet/ci.yaml";
    let workflow =
        "version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    run: [echo ok]\n";
    let head = f.push_files(&[
        (path, workflow),
        ("eng/.permissions", "version: 2\ninherit: false\ngrants:\n  alice: admin\n  bob: read\n  agent-build: read\n"),
    ]);
    let read = |pushers: Value, nonce| {
        post_signed(
            f.address,
            "/internal/facet/policy",
            json!({
                "repo_path":"org/repo", "caller":caller("bob"), "ci_pushers":pushers
            }),
            nonce,
        )
    };
    let (status, snapshot) = read(json!([]), "partial-ci-grant-01").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(snapshot["upstream_head"], head);
    assert_eq!(snapshot["policy_files"][path], workflow);
    assert_eq!(snapshot["ci_jobs"][path]["build"]["scope"], json!(["eng"]));
    assert_eq!(snapshot["ci_jobs"][path]["build"]["trigger"], "bob");
    assert_eq!(snapshot["ci_jobs"][path]["build"]["agent"], "agent-build");
    assert!(!snapshot.to_string().contains(".org/"));
    assert!(!snapshot.to_string().contains("secret/"));
    let (_, refused) = read(json!(["eve"]), "partial-ci-grant-02").await;
    assert_eq!(refused["ci_jobs"], json!({}));

    // The trigger cannot see a new grant to the agent in a closed folder.
    // The next claim must nevertheless see that the job now exceeds the trigger's scope.
    f.push_files(&[(
        "secret/.permissions",
        "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-build: read\n",
    )]);
    let (_, changed) = read(json!([]), "partial-ci-grant-03").await;
    assert_eq!(changed["ci_jobs"], json!({}));
    assert!(!changed.to_string().contains("secret/"));
}

async fn uncertain_machine(f: &Fixture, repo: &str, branch: &str) {
    let (status, response) = post_signed(
        f.address,
        "/internal/facet/service-account",
        json!({"repo_path":repo,"branch":branch,"machine_id":"mch_missing"}),
        "machine-uncertain-01",
    )
    .await;
    assert!(!status.is_success(), "{response}");
    assert!(response.get("declared").is_none());
}
#[tokio::test]
async fn machine_unknown_tenant() {
    uncertain_machine(&start_fixture(false).await, "org/other", "main").await;
}
#[tokio::test]
async fn machine_wrong_branch() {
    uncertain_machine(&start_fixture(false).await, "org/repo", "other").await;
}
#[tokio::test]
async fn machine_missing_branch() {
    uncertain_machine(&start_fixture(true).await, "org/repo", "main").await;
}
#[tokio::test]
async fn machine_invalid_rules() {
    let f = start_fixture(false).await;
    f.push_files(&[(".permissions", "invalid")]);
    uncertain_machine(&f, "org/repo", "main").await;
}
#[tokio::test]
async fn machine_denied_upstream() {
    let f = start_fixture(false).await;
    f.deny_upstream();
    uncertain_machine(&f, "org/repo", "main").await;
}
#[tokio::test]
async fn policy_ignores_derived_person() {
    let f = start_fixture(false).await;
    let mut c = caller("eve");
    c["derived_person"] = json!("alice");
    let (_, response) = post_signed(
        f.address,
        "/internal/facet/policy",
        json!({"repo_path":"org/repo","caller":c}),
        "derived-person-spoof",
    )
    .await;
    assert_eq!(response["status"], "unlisted");
}
#[tokio::test]
async fn oidc_requires_issuer_for_policy_and_repository_routes() {
    let f = fixture_with_provider(false, true).await;
    for (i, (path, op)) in [
        ("/internal/facet/policy", None),
        ("/internal/repo/bootstrap", Some("inspect")),
        ("/internal/repo/commit", None),
    ]
    .iter()
    .enumerate()
    {
        let mut v = json!({"branch":"main","repo_path":"org/repo","expected_upstream_head":f.head,"message":"write","caller":caller("alice"),"files":[{"path":"README.md","text":"edit"}]});
        if let Some(op) = op {
            v["operation"] = json!(op);
        }
        assert_eq!(
            post_signed(f.address, path, v, &format!("issuer-required-0{i}"))
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        post_signed(
            f.address,
            "/internal/repo/bootstrap",
            json!({"operation":"inspect","branch":"main","repo_path":"org/repo"}),
            "issuer-required-04"
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.upstream_head(), f.head);
}

#[tokio::test]
async fn web_commit_notifies_only_changed_paths() {
    let f = start_fixture(false).await;
    let (status,reply)=post_signed(f.address,"/internal/repo/commit",json!({"branch":"main","repo_path":"org/repo","expected_upstream_head":f.head,"message":"write","caller":caller("alice"),"files":[{"path":"README.md","text":"edit"},{"path":".permissions","text":"version: 2\ngrants:\n  alice: admin\n  carol: read\n"}]}),"web-notify-commit-01").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        f.notifications(),
        vec![
            json!({"trigger_event":"push:main","repo_id":"org/repo","ref":"main","head_sha":reply["sha"],"trigger_identity":"alice","changed_paths":["README.md"],"unmerged_commits":[],"unmerged_commits_truncated":false,"permissions_changed":false})
        ]
    );
}

#[tokio::test]
async fn folder_admin_can_reconcile_only_known_runners() {
    let f = start_fixture(false).await;
    let head = f.push_files(&[(
        "secret/.permissions",
        "version: 2\ninherit: false\ngrants: {alice: admin}\nsecrets: {ci: [TOKEN]}\n",
    )]);
    let runner = |dir| acl::workflow::derive_secret_runner_repo("default", "repo-id", dir);
    let known = runner("secret");
    let old = runner("old");
    let request = json!({"repo_path":"org/repo","caller":caller("alice"),"runner_query":{"workspace_id":"default","repo_id":"repo-id","names":[known,old]}});
    let (status, reply) = post_signed(
        f.address,
        "/internal/facet/policy",
        request,
        "runner-query-test-01",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        reply,
        json!({"upstream_head":head,"declarations":{known:["TOKEN"],old:null}})
    );
}

const PEOPLE: &str =
    "version: 3\nidentities:\n  alice: {sub: user_alice, iss: 'https://id.test'}\n";
const NEW: &str = "  jane: {sub: user_jane, iss: 'https://id.test'}\n";
const ROOT: &str = "version: 2\ngrants: {alice: admin}\n";
const JOINED: &str = "version: 2\ngrants: {alice: admin, jane: admin}\n";
fn onboarding(op: &str, head: &str, people: &str, root: &str) -> Value {
    json!({"operation":op,"repo_path":"org/repo","branch":"main","expected_upstream_head":head,"caller":{"iss":"https://id.test/","sub":"user_jane","emails":["jane@example.test"]},"message":"onboard","files":[{"path":".org/identities.yaml","text":people},{"path":".permissions","text":root}]})
}
#[tokio::test]
async fn join_adds_only_the_verified_writer() {
    let f = start_fixture(true).await;
    let head = f.push_files(&[(".org/identities.yaml", PEOPLE), (".permissions", ROOT)]);
    let req = onboarding("join", &head, &format!("{PEOPLE}{NEW}"), JOINED);
    let (status, v) = post_signed(
        f.address,
        "/internal/repo/bootstrap",
        req,
        "onboard-join-valid",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["sha"], f.upstream_head());
}
#[tokio::test]
async fn join_refuses_unrelated_or_unbound_changes() {
    let f = start_fixture(true).await;
    let head = f.push_files(&[(".org/identities.yaml", PEOPLE), (".permissions", ROOT)]);
    let base = onboarding("join", &head, &format!("{PEOPLE}{NEW}"), JOINED);
    let mut extra = base.clone();
    extra["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":"extra","text":"bad"}));
    let mut missing = base.clone();
    missing.as_object_mut().unwrap().remove("caller");
    let mut cases = vec![
        extra,
        missing,
        onboarding(
            "join",
            &head,
            &format!("{PEOPLE}{NEW}"),
            &JOINED.replace("alice: admin", "alice: read"),
        ),
    ];
    for altered in [
        NEW.replace("user_jane", "user_eve"),
        NEW.replace("id.test", "other.test"),
        NEW.replace("jane:", "alice:"),
        NEW.replace("sub:", "admin: true, sub:"),
        format!("{NEW}  eve: {{sub: user_eve}}\n"),
    ] {
        cases.push(onboarding(
            "join",
            &head,
            &format!("{PEOPLE}{altered}"),
            JOINED,
        ));
    }
    for (i, req) in cases.into_iter().enumerate() {
        assert_eq!(
            post_signed(
                f.address,
                "/internal/repo/bootstrap",
                req,
                &format!("invalid-join-case-{i}")
            )
            .await
            .0,
            StatusCode::FORBIDDEN,
            "{i}"
        );
        assert_eq!(f.upstream_head(), head);
    }
}
#[tokio::test]
async fn bootstrap_preserves_existing_rules_without_directory() {
    let f = start_fixture(true).await;
    let head = f.push_files(&[
        (".permissions", "version: 2\ngrants: {'@all': read}\n"),
        (".org/groups/eng.yaml", "version: 1\nmembers: []\n"),
    ]);
    let req = onboarding(
        "commit",
        &head,
        &format!("version: 3\nidentities:\n{NEW}"),
        "version: 2\ngrants: {'@all': read, jane: admin}\n",
    );
    let mut bad = req.clone();
    bad["files"][1]["text"] = json!("version: 2\ngrants: {jane: admin}\n");
    assert_eq!(
        post_signed(
            f.address,
            "/internal/repo/bootstrap",
            bad,
            "onboard-edit-root"
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.upstream_head(), head);
    let (status, v) = post_signed(
        f.address,
        "/internal/repo/bootstrap",
        req,
        "onboard-no-directory",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["sha"], f.upstream_head());
}

#[tokio::test]
async fn join_rejects_even_an_explicit_false_admin_field() {
    let f = start_fixture(true).await;
    let head = f.push_files(&[(".org/identities.yaml", PEOPLE), (".permissions", ROOT)]);
    let req = onboarding(
        "join",
        &head,
        &format!("{PEOPLE}{}", NEW.replace("sub:", "admin: false, sub:")),
        JOINED,
    );
    assert_eq!(
        post_signed(
            f.address,
            "/internal/repo/bootstrap",
            req,
            "join-no-admin-flag"
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.upstream_head(), head);
}

#[tokio::test]
async fn join_preserves_legacy_users_during_directory_migration() {
    let f = start_fixture(true).await;
    let head = f.push_files(&[(
        ".org/users.yaml",
        "version: 2\nusers:\n  alice: {sub: user_alice, iss: 'https://id.test'}\n",
    )]);
    let mut req = onboarding(
        "join",
        &head,
        &format!("{PEOPLE}{NEW}"),
        "version: 2\ngrants: {jane: admin}\n",
    );
    req["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":".org/users.yaml","text":null}));
    let (status, v) = post_signed(
        f.address,
        "/internal/repo/bootstrap",
        req,
        "onboard-join-legacy",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["sha"], f.upstream_head());
}

#[tokio::test]
async fn ci_dispatch_and_claim_match_pending_email_only() {
    let f = fixture_with_provider(true, true).await;
    let path = ".gitfacet/ci.yaml";
    f.push_files(&[
        (".org/identities.yaml","version: 3\nidentities:\n  pending: {email: pending@example.test}\n  agent-build: {type: service, sub: mch_build}\n"),
        (".permissions","version: 2\ngrants: {pending: admin, agent-build: read}\n"),
        (path,"version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    run: [echo ok]\n"),
    ]);
    for phase in ["dispatch", "claim", "unverified"] {
        let emails = if phase == "unverified" {
            json!([])
        } else {
            json!(["pending@example.test"])
        };
        let (status,reply)=post_signed(f.address,"/internal/facet/policy",json!({"repo_path":"org/repo","caller":{"iss":"https://id.test","sub":"user_123","emails":emails},"ci_pushers":[]}),&format!("pending-email-{phase}")).await;
        assert_eq!(status, StatusCode::OK);
        if phase == "unverified" {
            assert_eq!(reply["status"], "unlisted");
            assert!(reply.get("ci_jobs").is_none());
        } else {
            assert_eq!(
                reply["ci_jobs"][path]["build"]["trigger"], "pending",
                "{reply}"
            );
        }
    }
}

#[tokio::test]
async fn web_writes_respect_shared_push_permits() {
    let f = start_fixture(false).await;
    let permits = f.saturate_push_pool();
    assert_eq!(revoke_carol(&f).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.upstream_head(), f.head);
    drop(permits);
    assert_eq!(
        policy_for(&f, "alice", "pool-released-read").await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn web_writes_respect_shared_push_rate() {
    let f = start_fixture(false).await;
    f.exhaust_rate();
    assert_eq!(revoke_carol(&f).await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(f.upstream_head(), f.head);
}

#[tokio::test]
async fn partial_runner_queries_hide_unrelated_and_missing_folders_identically() {
    let f = start_fixture(false).await;
    let head=f.push_files(&[
        ("secret/.permissions","version: 2\ninherit: false\ngrants: {alice: admin}\nsecrets: {ci: [HIDDEN]}\n"),
        ("eng/.permissions","version: 2\ninherit: false\ngrants: {alice: admin, dave: admin, bob: read}\nsecrets: {ci: [KEEP]}\n"),
    ]);
    let runner = |dir| acl::derive_secret_runner_repo("default", "repo-id", dir);
    let known = runner("eng");
    let hidden = runner("secret");
    let missing = runner("missing");
    for user in ["dave", "bob"] {
        let request = json!({"repo_path":"org/repo","caller":caller(user),"runner_query":{"workspace_id":"default","repo_id":"repo-id","names":[known,hidden,missing]}});
        let (status, reply) = post_signed(
            f.address,
            "/internal/facet/policy",
            request,
            &format!("runner-privacy-{user}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let visible = if user == "dave" {
            json!(["KEEP"])
        } else {
            json!("skip")
        };
        assert_eq!(
            reply,
            json!({"upstream_head":head,"declarations":{known.as_str():visible,hidden.as_str():"skip",missing.as_str():"skip"}})
        );
    }
}

/// The author and committer of signed writes, and their audit event (Q-67, Q-68). Single-threaded
/// runtimes, so that the capture sees every task.
mod recorded_identity {
    use super::*;
    use log_capture::CaptureGuard;

    const COMMIT: &str = "/internal/repo/commit";
    const BOOTSTRAP: &str = "/internal/repo/bootstrap";
    const ZEROS: &str = "0000000000000000000000000000000000000000";

    fn write(head: &str, who: &str, files: Value) -> Value {
        json!({
            "repo_path":"org/repo", "branch":"main", "expected_upstream_head":head,
            "caller":{"iss":"https://id.test", "sub":format!("user_{who}"), "emails":[format!("{who}@example.test")]},
            "message":"canary-message", "files":files
        })
    }

    fn file(path: &str, text: &str) -> Value {
        json!([{"path":path, "text":text}])
    }

    /// Sends the request; returns the answer and the fields of its audit event, if any.
    async fn audited(
        f: &Fixture,
        path: &str,
        request: Value,
        nonce: &str,
    ) -> (StatusCode, Value, Option<String>) {
        let logs = CaptureGuard::start();
        let (status, reply) = post_signed(f.address, path, request, nonce).await;
        let logs = logs.take();
        let events: Vec<_> = logs
            .lines()
            .filter_map(|line| line.split_once("gitfacet::audit: repository write "))
            .map(|(_, fields)| fields.to_owned())
            .collect();
        assert!(events.len() <= 1, "{logs}");
        for absent in ["canary", "example.test", "README", "main"] {
            assert!(events.iter().all(|event| !event.contains(absent)), "{logs}");
        }
        (status, reply, events.into_iter().next())
    }

    /// Checks the author and committer of the upstream commit, dated within the last minute.
    fn assert_recorded_as(f: &Fixture, who: &str, message: &str) {
        let commit = f.upstream_commit();
        let date = commit
            .strip_prefix(&format!("author {who} "))
            .and_then(|rest| rest.split_once(" +0000\n"))
            .unwrap_or_else(|| panic!("{who} expected in {commit}"))
            .0;
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        assert!(now - date.parse::<u64>().unwrap() < 60, "{commit}");
        assert_eq!(
            commit,
            format!("author {who} {date} +0000\ncommitter {who} {date} +0000\n\n{message}")
        );
    }

    #[tokio::test]
    async fn a_request_cannot_name_the_author() {
        let f = start_fixture(false).await;
        let carole = json!({"name":"Carole Petit", "email":"carole@example.test"});
        let commit = write(&f.head, "alice", file("README.md", "edit"));
        let mut bootstrap = commit.clone();
        bootstrap["operation"] = json!("commit");
        let mut join = commit.clone();
        join["operation"] = json!("join");
        for (i, (path, request)) in [(COMMIT, commit), (BOOTSTRAP, bootstrap), (BOOTSTRAP, join)]
            .into_iter()
            .enumerate()
        {
            for field in ["author", "committer"] {
                for value in [&carole, &Value::Null] {
                    let mut request = request.clone();
                    request[field] = value.clone();
                    let nonce = format!("spoof-{i}-{field}-{}", value.is_null());
                    let (status, reply, event) = audited(&f, path, request, &nonce).await;
                    assert_eq!(status, StatusCode::BAD_REQUEST);
                    assert_eq!(reply["raw"], "author_not_allowed\n");
                    assert_eq!(event, None);
                }
            }
        }
        assert_eq!(f.upstream_head(), f.head);
    }

    #[tokio::test]
    async fn a_web_commit_names_the_directory_entry_and_verified_email() {
        let f = start_fixture(false).await;
        let mut request = write(&f.head, "alice", file("README.md", "canary"));
        request["message"] = json!("canary-message\n\nauthor Carole <c@x> 1 +0000");
        // The name of the directory entry bound to the subject, not the one the email suggests.
        request["caller"]["emails"] = json!(["Carole.Petit@example.test"]);
        let (status, reply, event) = audited(&f, COMMIT, request, "recorded-commit-01").await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let first = f.upstream_head();
        assert_eq!(reply["sha"], first);
        assert_recorded_as(
            &f,
            "alice <carole.petit@example.test>",
            "canary-message\n\nauthor Carole <c@x> 1 +0000",
        );
        assert_eq!(
            event.unwrap(),
            format!(
                r#"operation="commit" result="accepted" person="alice" subject="user_alice" tenant="default" repo="org/repo" default_branch=true head_before="{}" head_after="{first}""#,
                f.head
            )
        );

        let mut request = write(&first, "alice", file("README.md", "again"));
        request["caller"]["emails"] = json!([]);
        let (status, reply, _) = audited(&f, COMMIT, request, "recorded-commit-02").await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let fallback = "alice <alice@users.noreply.gitfacet.com>";
        assert_recorded_as(&f, fallback, "canary-message");
    }

    #[tokio::test]
    async fn refused_web_commits_are_recorded_without_their_path() {
        let f = start_fixture(false).await;
        let edit = || file("README.md", "canary");
        let old = f.head.clone();
        let head = f.push_files(&[("README.md", "newer")]);
        for (i, (base, who, files, status, person, code)) in [
            (&head, "bob", edit(), 403, Some("bob"), "unauthorized"),
            (&head, "mallory", edit(), 403, None, "unauthorized"),
            (&old, "mallory", edit(), 403, None, "unauthorized"),
            (&old, "alice", edit(), 409, Some("alice"), "fast-forward"),
            (
                &head,
                "alice",
                file("README.md/x", "canary"),
                422,
                Some("alice"),
                "format",
            ),
            (
                &head,
                "alice",
                file("README.md", "newer"),
                422,
                Some("alice"),
                "empty-commit",
            ),
            (
                &head,
                "alice",
                file(".permissions", "canary"),
                422,
                Some("alice"),
                "format",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let nonce = format!("refused-commit-{i}");
            let (got, reply, event) = audited(&f, COMMIT, write(base, who, files), &nonce).await;
            assert_eq!(got.as_u16(), status, "{i}: {reply}");
            let person = person.map_or(String::new(), |p| format!(r#"person="{p}" "#));
            assert_eq!(
                event.unwrap(),
                format!(
                    r#"operation="commit" result="refused" {person}subject="user_{who}" tenant="default" repo="org/repo" default_branch=true head_before="{head}" refusal_codes="{code}""#
                ),
                "{i}"
            );
            assert_eq!(f.upstream_head(), head);
        }

        f.protect_upstream();
        let request = write(&head, "alice", edit());
        let (status, _, event) = audited(&f, COMMIT, request, "refused-upstream-1").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let event = event.unwrap();
        assert!(
            event.contains(r#"result="refused" person="alice""#),
            "{event}"
        );
        assert!(event.ends_with(r#"refusal_codes="upstream""#), "{event}");
        assert_eq!(f.upstream_head(), head);
    }

    #[tokio::test]
    async fn a_web_commit_cannot_probe_hidden_files() {
        let f = start_fixture(false).await;
        f.push_files(&[(
            ".permissions",
            "version: 2\ngrants:\n  alice: admin\n  bob: write\n  carol: read\n",
        )]);
        let head = f.push_link("link", "secret/flag.txt");
        // The same answer for a hidden file, a missing one, a guessed content and a hidden link.
        let mut nonce = 0;
        let mut answer = async |path: &str, text: Value, visible: bool| {
            let mut files = json!([{"path":path, "text":text}]);
            if visible {
                let edit = json!({"path":"README.md", "text":"canary"});
                files.as_array_mut().unwrap().push(edit);
            }
            nonce += 1;
            let request = write(&head, "bob", files);
            let (status, reply, event) =
                audited(&f, COMMIT, request, &format!("probe-hidden-{nonce:04}")).await;
            let reply = reply.to_string();
            assert!(reply.contains(path), "{path}: {reply} {event:?}");
            (status, reply.replace(path, "PATH"), event)
        };
        let expected = answer("secret/missing.txt", json!("text"), false).await;
        assert_eq!(expected.0, StatusCode::FORBIDDEN);
        for visible in [false, true] {
            for (path, text) in [
                ("secret/missing.txt", Value::Null),
                ("secret/flag.txt", Value::Null),
                ("secret/flag.txt", json!("another text")),
                ("secret/flag.txt", json!("top secret payload\n")),
                ("secret/flag.txt/below", json!("text")),
                ("link", json!("text")),
                ("link", Value::Null),
            ] {
                let got = answer(path, text.clone(), visible).await;
                assert_eq!(got, expected, "{path} {text} {visible}");
            }
        }
        assert_eq!(f.upstream_head(), head);
    }

    #[tokio::test]
    async fn an_onboarding_commit_names_the_entry_it_proves() {
        let f = start_fixture(true).await;
        let head = f.push_files(&[(".org/identities.yaml", PEOPLE), (".permissions", ROOT)]);
        let forged = NEW.replace("user_jane", "user_eve");
        let request = onboarding("join", &head, &format!("{PEOPLE}{forged}"), JOINED);
        let (status, _, event) = audited(&f, BOOTSTRAP, request, "onboard-forged-1").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let place = r#"subject="user_jane" tenant="default" repo="org/repo" default_branch=true"#;
        assert_eq!(
            event.unwrap(),
            format!(
                r#"operation="onboarding" result="refused" {place} head_before="{head}" refusal_codes="unauthorized""#
            )
        );
        assert_eq!(f.upstream_head(), head);

        let request = onboarding("join", &head, &format!("{PEOPLE}{NEW}"), JOINED);
        let (status, reply, event) = audited(&f, BOOTSTRAP, request, "onboard-proved-1").await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        assert_recorded_as(&f, "jane <jane@example.test>", "onboard");
        assert_eq!(
            event.unwrap(),
            format!(
                r#"operation="onboarding" result="accepted" person="jane" {place} head_before="{head}" head_after="{}""#,
                f.upstream_head()
            )
        );
    }

    #[tokio::test]
    async fn only_an_empty_directory_is_initialized_without_a_person() {
        let f = start_fixture(true).await;
        let people = "version: 3\nidentities: {}\n";
        let mut request = onboarding("commit", "", people, "version: 2\ngrants: {}\n");
        request["expected_upstream_head"] = Value::Null;
        request.as_object_mut().unwrap().remove("caller");
        let mut claimed = request.clone();
        claimed["files"][0]["text"] = json!(format!("version: 3\nidentities:\n{NEW}"));
        let (status, _, _) = audited(&f, BOOTSTRAP, claimed, "unowned-claimed-1").await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, reply, event) =
            audited(&f, BOOTSTRAP, request.clone(), "unowned-first-01").await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let gateway = "gitfacet[bot] <gitfacet[bot]@users.noreply.gitfacet.com>";
        assert_recorded_as(&f, gateway, "onboard");
        let head = f.upstream_head();
        assert_eq!(
            event.unwrap(),
            format!(
                r#"operation="onboarding" result="accepted" subject="" tenant="default" repo="org/repo" default_branch=true head_before="{ZEROS}" head_after="{head}""#
            )
        );

        // Neither a second initialization nor a normal write can use that identity.
        request["expected_upstream_head"] = json!(head);
        let (status, _, _) = audited(&f, BOOTSTRAP, request.clone(), "unowned-again-01").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        request.as_object_mut().unwrap().remove("operation");
        let (status, reply, event) = audited(&f, COMMIT, request, "unowned-commit-1").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(reply["raw"], "invalid_caller\n");
        assert_eq!(event, None);
        assert_eq!(f.upstream_head(), head);
    }

    #[tokio::test]
    async fn a_write_ends_and_is_recorded_when_the_client_is_gone() {
        let f = start_fixture(false).await;
        let tick = std::time::Duration::from_millis(100);
        let logs = CaptureGuard::start();
        let lock = f.write_lock().lock_owned().await;
        let request = write(&f.head, "alice", file("README.md", "edit"));
        let idle = f.free_write_permits();
        let admitted = async {
            while f.free_write_permits() == idle {
                tokio::time::sleep(tick).await;
            }
        };
        tokio::select! {
            _ = post_signed(f.address, COMMIT, request, "client-gone-0001") => panic!("answered"),
            _ = admitted => {}
        }
        // The connection is closed: leave the gateway the time to notice.
        tokio::time::sleep(5 * tick).await;
        assert!(f.free_write_permits() < idle);
        drop(lock);
        let mut seen = String::new();
        for _ in 0..100 {
            tokio::time::sleep(tick).await;
            seen.push_str(&logs.take());
            if seen.contains("gitfacet::audit") {
                break;
            }
        }
        assert!(
            seen.contains(r#"operation="commit" result="accepted""#),
            "{seen}"
        );
        assert_ne!(f.upstream_head(), f.head);
    }
}
