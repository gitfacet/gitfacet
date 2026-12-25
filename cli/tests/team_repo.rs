//! `gfct member` and `gfct repo` against a mock web app: every command, `--json`, `GF_WORKSPACE` and
//! refusals.

#[allow(dead_code)]
#[path = "control/fixture.rs"]
mod fixture;

use std::path::{Path, PathBuf};

use fixture::{
    answer, gfct, gfct_env, jwt, ok, refused, stdout, temp_dir, write_hosts, Answer, Mock, Request,
    EMAIL,
};
use serde_json::{json, Value};

const REPO: &str = "0b9f6c1e-3f52-4c55-9d0e-2f7f7b0f3a11";
const GITHUB_REPO: &str = "5d1c2f7a-90ab-4a7e-8f21-6f0f4a1d9c22";
const BARE_REPO: &str = "9a4e7d30-1b2c-4d5e-8f90-a1b2c3d4e5f6";

fn policy() -> Value {
    json!({
        "enabled": true, "protectedPaths": ["deploy/**", ".org/**"], "requireThirdPartyApproval": true,
        "requireGreenCi": false, "requiredApprovals": 2, "requireResolvedThreads": true,
        "requiredChecks": ["test", "lint"], "requirePullRequestOnDefaultBranch": true,
    })
}

/// The web app, for an admin of `acme` who is a plain member of `beta` and is not in any other.
fn reply(origin: &str, r: &Request) -> Answer {
    let refuse = |status, error: &str| answer(status, json!({ "error": error }));
    if r.authorization != format!("Bearer {}", api_token(origin)) {
        return refuse(401, "unauthorized");
    }
    let path = r.path.strip_prefix("/api/v1/workspaces/");
    let segments: Vec<&str> = path.unwrap_or_default().split('/').collect();
    let body = r.json();
    let ok = || answer(200, json!({ "ok": true }));
    match (r.method.as_str(), segments.as_slice()) {
        ("GET", ["empty", "members"]) => answer(200, json!({ "members": [], "invitations": [] })),
        ("GET", ["empty", "repos"]) => answer(
            200,
            json!({ "workspace": null, "managedRepos": [], "installations": [] }),
        ),
        (_, ["beta", ..]) => refuse(403, "not_admin"),
        ("GET", ["acme", "members"]) => answer(
            200,
            json!({
                "members": [
                    { "userId": "user_1", "name": "Ada", "email": EMAIL, "role": "org:admin", "owner": true, "imageUrl": null },
                    { "userId": "user_2", "name": "Ti\u{1b}[31mm", "email": "tim@acme.test", "role": "org:member", "imageUrl": null },
                ],
                "invitations": [{ "id": "inv1", "email": "new@acme.test", "role": "org:admin", "createdAt": 1_700_000_000_000_i64 }],
            }),
        ),
        ("POST", ["acme", "invitations"]) => match body["emails"][0].as_str() {
            Some("nope") => answer(
                400,
                json!({ "error": "invalid_email", "invalid": ["nope"] }),
            ),
            Some("many") => answer(400, json!({ "error": "too_many", "max": 20 })),
            _ => answer(
                200,
                json!({ "sent": ["bob@acme.test"], "skipped": [
                    { "email": "tim@acme.test", "reason": "member" }, { "email": "new@acme.test", "reason": "pending" },
                ] }),
            ),
        },
        ("DELETE", ["acme", "invitations", "inv1"]) => ok(),
        ("PATCH", ["acme", "members", "user_2"]) => {
            answer(200, json!({ "ok": true, "role": body["role"] }))
        }
        ("PATCH", ["acme", "members", "me"]) => refuse(400, "own_role"),
        ("DELETE", ["acme", "members", "user_2"]) => ok(),
        ("DELETE", ["acme", "members", "me"]) => refuse(400, "own_membership"),
        ("DELETE", ["acme", "members", "user_1"]) => refuse(403, "owner"),
        ("GET", ["acme", "repos"]) => answer(
            200,
            json!({
                "workspace": { "id": "w1", "slug": "acme", "name": "Acme" },
                "managedRepos": [
                    { "id": REPO, "repoSlug": "handbook", "defaultBranch": "main", "private": true, "enabled": true, "provisioningState": "ready", "provisioningError": null },
                    { "id": BARE_REPO, "repoSlug": "notes", "defaultBranch": "main", "private": true, "enabled": false, "provisioningState": "failed", "provisioningError": "storage rate limited" },
                ],
                "installations": [{ "installationId": 7, "accountLogin": "acme", "repos": [
                    { "id": GITHUB_REPO, "githubRepo": "acme/site", "defaultBranch": "trunk", "enabled": false },
                ] }],
            }),
        ),
        ("POST", ["acme", "repos"]) if body["repoSlug"] == "busy" => Answer {
            headers: "Retry-After: 42\r\n".into(),
            ..refuse(503, "unavailable")
        },
        ("POST", ["acme", "repos"]) if body["repoSlug"] == "Not a slug" => answer(
            400,
            json!({ "error": "invalid_request", "message": "Choose a repository name." }),
        ),
        ("POST", ["acme", "repos"]) => {
            let created = body["repoSlug"] != "handbook";
            let slug = body["repoSlug"].as_str().unwrap();
            answer(
                if created { 201 } else { 200 },
                json!({ "created": created, "repo": {
                    "id": REPO, "repoSlug": slug, "publicName": format!("acme/{slug}"), "defaultBranch": "main",
                    "private": true, "enabled": true, "provisioningState": "ready", "provisioningError": null,
                } }),
            )
        }
        ("PATCH", ["acme", "repos", REPO]) => {
            answer(200, json!({ "id": REPO, "enabled": body["enabled"] }))
        }
        ("PATCH", ["acme", "repos", BARE_REPO]) => refuse(409, "not_ready"),
        ("GET", ["acme", "repos", BARE_REPO, "pull-protection"])
        | ("DELETE", ["acme", "repos", REPO, "pull-protection"]) => {
            answer(200, json!({ "policy": null }))
        }
        ("PUT", ["acme", "repos", REPO, "pull-protection"]) if body["requiredApprovals"] == 9 => {
            refuse(400, "invalid_request")
        }
        ("GET" | "PUT", ["acme", "repos", REPO, "pull-protection"]) => {
            let mut policy = policy();
            for (key, value) in body.as_object().into_iter().flatten() {
                policy[key] = value.clone();
            }
            answer(200, json!({ "policy": policy }))
        }
        _ => refuse(404, "not_found"),
    }
}

fn api_token(origin: &str) -> String {
    // The same on both sides, whenever they compute it.
    jwt(&format!("{origin}/api/v1"), 4_102_444_800, "secret-api")
}

/// A mock web app and a configuration directory signed in to it.
fn setup() -> (Mock, PathBuf) {
    let web = Mock::start(reply);
    let dir = temp_dir();
    write_hosts(
        &dir,
        json!({ &web.origin: { "active": "work", "profiles": { "work": {
            "issuer": format!("{}/api/auth", web.origin), "client_id": "gfct", "email": EMAIL,
            "token_endpoint": format!("{}/api/auth/oauth2/token", web.origin),
            "api_url": web.origin, "api_token": api_token(&web.origin), "api_token_exp": 4_102_444_800_i64,
        } } } }),
    );
    (web, dir)
}

/// Runs a command on `acme`: its output, and the only request it sent as `METHOD path body`.
fn run(web: &Mock, dir: &Path, args: &[&str]) -> (String, String, Value) {
    let out = ok(gfct(dir, &[args, &["-w", "acme"]].concat()));
    let r = web.one();
    let path = r.path.strip_prefix("/api/v1/workspaces/acme/").unwrap();
    (out, format!("{} {path}", r.method), r.json())
}

#[test]
fn member_list_shows_people_then_pending_invitations() {
    let (web, dir) = setup();
    let (out, request, _) = run(&web, &dir, &["member", "list"]);
    assert_eq!(request, "GET members");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], format!("user_1  {EMAIL}  Ada  owner"));
    assert!(lines[1].starts_with("user_2  tim@acme.test  Ti"), "{out}");
    assert!(lines[1].ends_with("  member"), "{out}");
    assert_eq!(lines[3], "inv1  new@acme.test  invited as admin");
    assert!(!out.contains('\u{1b}'), "{out}");

    let out = ok(gfct(&dir, &["member", "list", "-w", "empty"]));
    assert!(out.contains("No pending invitation."), "{out}");
}

#[test]
fn member_invite_sends_every_address_and_reports_each() {
    let (web, dir) = setup();
    let people = ["bob@acme.test", "tim@acme.test", "new@acme.test"];
    let (out, request, body) = run(&web, &dir, &[&["member", "invite"], &people[..]].concat());
    assert_eq!(request, "POST invitations");
    assert_eq!(
        body,
        json!({ "emails": people, "role": "org:member", "notify": true })
    );
    assert_eq!(
        out,
        "Invited bob@acme.test\nSkipped tim@acme.test: already a member\nSkipped new@acme.test: already invited\n"
    );

    let args = [
        "member",
        "invite",
        "bob@acme.test",
        "--role",
        "admin",
        "--no-notify",
    ];
    let (out, _, body) = run(&web, &dir, &args);
    assert_eq!(
        body,
        json!({ "emails": ["bob@acme.test"], "role": "org:admin", "notify": false })
    );
    assert!(out.contains("No email was sent"), "{out}");
}

#[test]
fn member_changes_name_the_person_or_the_invitation() {
    let (web, dir) = setup();
    let (out, request, _) = run(&web, &dir, &["member", "revoke-invite", "inv1"]);
    assert_eq!(request, "DELETE invitations/inv1");
    assert_eq!(out, "Invitation revoked.\n");

    for role in ["admin", "member"] {
        let args = ["member", "set-role", "user_2", "--role", role];
        let (out, request, body) = run(&web, &dir, &args);
        assert_eq!(request, "PATCH members/user_2");
        assert_eq!(body, json!({ "role": format!("org:{role}") }));
        assert_eq!(out, format!("Role set to {role}.\n"));
    }

    let (out, request, _) = run(&web, &dir, &["member", "remove", "user_2"]);
    assert_eq!(request, "DELETE members/user_2");
    assert_eq!(out, "Removed from the workspace.\n");
}

#[test]
fn repo_list_shows_hosted_and_connected_repositories() {
    let (web, dir) = setup();
    let (out, request, _) = run(&web, &dir, &["repo", "list"]);
    assert_eq!(request, "GET repos");
    assert_eq!(
        out,
        format!(
            "{REPO}  handbook  main  open  on GitFacet\n\
             {BARE_REPO}  notes  main  creation failed  on GitFacet\n\
             {GITHUB_REPO}  acme/site  trunk  closed  on GitHub\n"
        )
    );
    let out = ok(gfct(&dir, &["repo", "list", "-w", "empty"]));
    assert_eq!(out, "No repository yet.\n");
}

#[test]
fn repo_create_tells_a_new_repository_from_an_existing_one() {
    let (web, dir) = setup();
    let (out, request, body) = run(&web, &dir, &["repo", "create", "brain"]);
    assert_eq!(request, "POST repos");
    assert_eq!(body, json!({ "repoSlug": "brain" }));
    assert_eq!(out, format!("Created acme/brain  {REPO}\n"));

    let (out, _, _) = run(&web, &dir, &["repo", "create", "handbook"]);
    assert_eq!(out, format!("Already there: acme/handbook  {REPO}\n"));

    let args = ["repo", "create", "brain", "--default-branch", "main"];
    let (out, _, body) = run(&web, &dir, &args);
    assert_eq!(
        body,
        json!({ "repoSlug": "brain", "defaultBranch": "main" })
    );
    assert!(!out.contains("default branch"), "{out}");
    let args = ["repo", "create", "brain", "--default-branch", "trunk"];
    let (out, _, _) = run(&web, &dir, &args);
    assert!(out.contains("Its default branch is main"), "{out}");
}

#[test]
fn repo_update_opens_or_closes_and_needs_one_of_the_two() {
    let (web, dir) = setup();
    for (flag, enabled, state) in [("--enable", true, "open"), ("--disable", false, "closed")] {
        let (out, request, body) = run(&web, &dir, &["repo", "update", REPO, flag]);
        assert_eq!(request, format!("PATCH repos/{REPO}"));
        assert_eq!(body, json!({ "enabled": enabled }));
        assert_eq!(out, format!("Repository {state}.\n"));
    }
    for flags in [&[][..], &["--enable", "--disable"]] {
        refused(gfct(
            &dir,
            &[&["repo", "update", REPO, "-w", "acme"], flags].concat(),
        ));
    }
    assert!(web.take().is_empty());
}

#[test]
fn repo_protection_is_shown_and_reset() {
    let (web, dir) = setup();
    let path = format!("repos/{REPO}/pull-protection");
    let (out, request, _) = run(&web, &dir, &["repo", "protection", "get", REPO]);
    assert_eq!(request, format!("GET {path}"));
    for line in [
        "Merge protection is on.",
        "  approvals: 2",
        "  passing checks: test, lint",
        "  resolved discussions: required",
        "  no direct push to the default branch: saved, not enforced yet",
        "Protected paths: deploy/**, .org/**",
        "  approval of someone else: required",
        "  every check passing: not required",
    ] {
        assert!(out.lines().any(|l| l == line), "{line} in {out}");
    }

    let (out, request, _) = run(&web, &dir, &["repo", "protection", "reset", REPO]);
    assert_eq!(request, format!("DELETE {path}"));
    assert!(out.starts_with("No merge protection"), "{out}");
    let (out, _, _) = run(&web, &dir, &["repo", "protection", "get", BARE_REPO]);
    assert!(out.starts_with("No merge protection"), "{out}");
}

#[test]
fn repo_protection_set_sends_only_the_settings_given() {
    let (web, dir) = setup();
    let set = |flags: &[&str]| {
        let args = [&["repo", "protection", "set", REPO], flags].concat();
        let (out, request, body) = run(&web, &dir, &args);
        assert_eq!(request, format!("PUT repos/{REPO}/pull-protection"));
        (out, body)
    };
    assert_eq!(set(&["--enabled"]).1, json!({ "enabled": true }));
    let (out, body) = set(&["--enabled=false"]);
    assert_eq!(body, json!({ "enabled": false }));
    assert!(out.starts_with("Merge protection is off"), "{out}");
    assert_eq!(
        set(&[
            "--require-pr",
            "--required-approvals",
            "2",
            "--require-resolved-threads=true",
            "--required-checks",
            "test, lint",
            "--protected-paths",
            "deploy/**,.org/**",
            "--require-third-party-approval=false",
            "--require-green-ci",
        ])
        .1,
        json!({
            "requirePullRequestOnDefaultBranch": true, "requiredApprovals": 2, "requireResolvedThreads": true,
            "requiredChecks": ["test", "lint"], "protectedPaths": ["deploy/**", ".org/**"],
            "requireThirdPartyApproval": false, "requireGreenCi": true,
        })
    );
    // An empty list clears the setting.
    assert_eq!(
        set(&["--required-checks", "", "--protected-paths="]).1,
        json!({ "requiredChecks": [], "protectedPaths": [] })
    );

    refused(gfct(
        &dir,
        &["repo", "protection", "set", REPO, "-w", "acme"],
    ));
    assert!(web.take().is_empty(), "nothing to change, nothing sent");
}

#[test]
fn repo_protection_set_reads_json_from_a_file_or_standard_input() {
    let (web, dir) = setup();
    let get = ["repo", "protection", "get", REPO, "-w", "acme", "--json"];
    let saved = ok(gfct(&dir, &get));
    web.take();
    let file = dir.join("policy.json");
    std::fs::write(&file, &saved).unwrap();
    let file = file.to_str().unwrap();
    let set = ["repo", "protection", "set", REPO, "-w", "acme"];

    // The answer of `get --json` goes back in as it is, and an option wins over the file.
    let flags = ["--from-json", file, "--required-approvals", "1"];
    ok(gfct(&dir, &[&set[..], &flags].concat()));
    let mut expected = policy();
    expected["requiredApprovals"] = json!(1);
    assert_eq!(web.one().json(), expected);

    let from_stdin = [&set[..], &["--from-json", "-"]].concat();
    ok(gfct_env(&dir, &from_stdin, &[], r#"{ "enabled": true }"#));
    assert_eq!(web.one().json(), json!({ "enabled": true }));

    for (input, error) in [
        ("not json", "is not JSON"),
        ("[]", "holds no merge protection settings"),
        (
            r#"{ "policy": null }"#,
            "holds no merge protection settings",
        ),
    ] {
        let err = refused(gfct_env(&dir, &from_stdin, &[], input));
        assert!(err.contains(error), "{err}");
    }
    let missing = [&set[..], &["--from-json", "/nowhere/policy.json"]].concat();
    assert!(refused(gfct(&dir, &missing)).contains("cannot read /nowhere/policy.json"));
    assert!(web.take().is_empty());
}

#[test]
fn the_workspace_comes_from_the_option_or_the_environment() {
    let (web, dir) = setup();
    let env = [("GF_WORKSPACE", "acme")];
    for args in [["member", "list"], ["repo", "list"]] {
        ok(gfct_env(&dir, &args, &env, ""));
        assert!(web.one().path.starts_with("/api/v1/workspaces/acme/"));
        // The option wins, before or after the subcommand.
        for args in [
            [args[0], "-w", "empty", args[1]],
            [args[0], args[1], "--workspace", "empty"],
        ] {
            ok(gfct_env(&dir, &args, &env, ""));
            assert!(web.one().path.starts_with("/api/v1/workspaces/empty/"));
        }
        let err = refused(gfct(&dir, &args));
        assert!(err.contains("GF_WORKSPACE"), "{err}");
        let out = gfct(&dir, &[&args[..], &["--json"]].concat());
        assert!(!out.status.success());
        let answer: Value = serde_json::from_str(&stdout(&out)).unwrap();
        assert_eq!(answer["error"], "failed");
    }
    // Neither a workspace nor an id can reach another route.
    refused(gfct(
        &dir,
        &["member", "remove", "../repos?x", "-w", "a/../acme"],
    ));
    assert_eq!(
        web.one().path,
        "/api/v1/workspaces/a%2F..%2Facme/members/..%2Frepos%3Fx"
    );
}

#[test]
fn json_prints_the_answer_or_the_error() {
    let (web, dir) = setup();
    let json_of = |args: &[&str]| -> (bool, Value) {
        let out = gfct(&dir, &[args, &["--json"]].concat());
        let value = serde_json::from_str(&stdout(&out)).unwrap();
        (out.status.success(), value)
    };
    let (ok, value) = json_of(&["member", "list", "-w", "acme"]);
    assert!(ok);
    assert_eq!(value["members"][0]["userId"], "user_1");
    let (ok, value) = json_of(&["repo", "create", "brain", "-w", "acme"]);
    assert!(ok && value["created"] == true, "{value}");
    let (ok, value) = json_of(&["repo", "protection", "get", REPO, "-w", "acme"]);
    assert!(ok);
    assert_eq!(value, json!({ "policy": policy() }));
    let (ok, value) = json_of(&["member", "remove", "user_1", "-w", "acme"]);
    assert!(!ok);
    assert_eq!(value["error"], "owner");
    assert_eq!(web.take().len(), 4);
}

#[test]
fn refusals_say_what_to_do() {
    let (_web, dir) = setup();
    for (args, error) in [
        (
            &["member", "invite", "nope"][..],
            "invalid email address: nope",
        ),
        (&["member", "invite", "many"], "at most 20"),
        (
            &["member", "set-role", "me", "--role", "member"],
            "cannot change your own role",
        ),
        (&["member", "remove", "me"], "cannot remove yourself"),
        (
            &["member", "remove", "user_1"],
            "the owner of the workspace",
        ),
        (&["member", "remove", "user_9"], "not found"),
        (
            &["repo", "create", "Not a slug"],
            "Choose a repository name.",
        ),
        (&["repo", "create", "busy"], "retry in 42 s"),
        (&["repo", "update", BARE_REPO, "--enable"], "not ready yet"),
        (
            &[
                "repo",
                "protection",
                "set",
                REPO,
                "--required-approvals",
                "9",
            ],
            "refused these values",
        ),
    ] {
        let err = refused(gfct(&dir, &[args, &["-w", "acme"]].concat()));
        assert!(err.contains(error), "{args:?}: {err}");
    }
    let err = refused(gfct(&dir, &["repo", "create", "brain", "-w", "beta"]));
    assert!(err.contains("only an admin"), "{err}");
    let err = refused(gfct(&dir, &["repo", "list", "-w", "other"]));
    assert!(err.contains("not found, or not visible to you"), "{err}");
}
