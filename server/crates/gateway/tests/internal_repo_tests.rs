//! HTTP integration tests for the HMAC-authenticated repository control-plane routes.
//!
//! The shared fixture is the real bare-upstream fixture used by the facet API tests. Including it
//! keeps these tests on the same in-process Smart HTTP upstream and policy store, so the routes are
//! exercised through their complete network and Git paths.

mod shared {
    include!("facet_read_tests.rs");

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
    assert!(inspected["entries"].as_array().unwrap().is_empty());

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
    let (status, _) = revoke_carol(&f).await;
    std::fs::remove_file(lock).unwrap();
    assert_ne!(f.upstream_head(), f.head);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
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
