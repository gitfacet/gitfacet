//! HTTP integration tests for the HMAC-authenticated repository control-plane routes.
//!
//! The shared fixture is the real bare-upstream fixture used by the facet API tests. Including it
//! keeps these tests on the same in-process Smart HTTP upstream and policy store, so the routes are
//! exercised through their complete network and Git paths.

mod shared {
    include!("facet_read_tests.rs");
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
