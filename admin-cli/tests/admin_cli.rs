//! Every `gfct-admin` command against a mock web app that makes and checks the tokens. The mock also
//! asserts that no command ever prints one.

#[allow(dead_code)]
#[path = "../../cli/tests/control/mock.rs"]
mod mock;

use std::path::{Path, PathBuf};
use std::process::Output;

use mock::{
    answer, hosts, jwt, now, ok, refused, run, stdout, temp_dir, write_hosts, Answer, Mock, EMAIL,
};
use serde_json::{json, Value};

const GATEWAY: &str = "https://git.acme.test";
const NEWCOMER: &str = "new@acme.test";
const LINK: &str = "https://app.acme.test/sign-up?enrollment=-pabc";

/// The web app. A refresh token, usable once, gives an admin's token; the other two are stored as
/// they are. Like the real app: 404 to someone who is not a platform admin, 403 to a token that can
/// only create or join a workspace.
fn web() -> Mock {
    Mock::start(|origin, r| {
        let resource = format!("{origin}/api/v1");
        if (r.method.as_str(), r.path.as_str()) == ("POST", "/api/auth/oauth2/token") {
            let expected = r.form("refresh_token").as_deref() == Some("rt-1")
                && r.form("resource") == Some(resource.clone());
            if !expected {
                return answer(400, json!({ "error": "invalid_grant" }));
            }
            let token = jwt(&resource, now() + 3600, "secret-admin");
            return answer(
                200,
                json!({ "access_token": token, "refresh_token": "rt-2" }),
            );
        }
        let Some(path) = r.path.strip_prefix("/api/v1") else {
            return answer(404, json!({ "error": "not_found" }));
        };
        match r.authorization.rsplit('.').next() {
            Some("secret-admin") => admin_api(&r.method, path),
            Some("secret-member") => answer(404, json!({ "error": "not_found" })),
            Some("secret-onboarding") => answer(403, json!({ "error": "insufficient_scope" })),
            _ => answer(401, json!({ "error": "unauthorized" })),
        }
    })
}

fn admin_api(method: &str, path: &str) -> Answer {
    let enrollment = json!({
        "id": "-pabc", "email": NEWCOMER, "note": null, "status": "pending", "expires_at": "2027-01-08T00:00:00.000Z",
    });
    match (method, path) {
        ("GET", "/admin/pending-users") => answer(
            200,
            json!({ "users": [
                { "id": "user_2", "email": NEWCOMER, "name": "New\u{1b}[31m Comer", "created_at": "2026-12-25T10:00:00.000Z" },
                { "id": "user_3", "email": "quiet@acme.test", "name": "", "created_at": "2026-12-24T10:00:00.000Z" },
            ] }),
        ),
        ("GET", "/admin/enrollments") => answer(200, json!({ "enrollments": [enrollment] })),
        ("POST", "/admin/enrollments") => answer(
            201,
            json!({ "enrollment": enrollment, "link": LINK, "emailed": false }),
        ),
        ("POST", "/admin/enrollments/-pabc/resend") => answer(
            200,
            json!({ "enrollment": enrollment, "link": LINK, "emailed": true }),
        ),
        ("DELETE", "/admin/enrollments/-pabc") => answer(200, json!({ "revoked": true })),
        ("GET", "/admin/workspaces") => answer(
            200,
            json!({ "workspaces": [{ "id": "org_1", "slug": "acme", "name": "Acme", "members": 3, "owners": [EMAIL, NEWCOMER] }] }),
        ),
        _ => answer(404, json!({ "error": "not_found" })),
    }
}

/// The sign-ins `gfct` leaves behind: an admin with a browser (active), and two people signed in
/// with an emailed code.
fn signed_in(web: &Mock) -> PathBuf {
    let profile = |extra: Value| {
        let mut host = json!({
            "issuer": format!("{}/api/auth", web.origin),
            "client_id": "gfct",
            "token_endpoint": format!("{}/api/auth/oauth2/token", web.origin),
        });
        let fields = extra.as_object().unwrap().clone();
        host.as_object_mut().unwrap().extend(fields);
        host
    };
    let by_code = |tag: &str| {
        let token = jwt(&format!("{}/api/v1", web.origin), now() + 3600, tag);
        profile(json!({
            "api_url": web.origin, "api_token": token, "api_token_exp": now() + 3600,
        }))
    };
    let dir = temp_dir();
    write_hosts(
        &dir,
        json!({ GATEWAY: { "active": "root", "profiles": {
            "root": profile(json!({ "refresh_token": "rt-1" })),
            "member": by_code("secret-member"),
            "newcomer": by_code("secret-onboarding"),
        } } }),
    );
    dir
}

fn admin_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    run(env!("CARGO_BIN_EXE_gfct-admin"), dir, args, env, "")
}

fn admin(dir: &Path, args: &[&str]) -> Output {
    admin_env(dir, args, &[])
}

/// The answer printed with `--json`.
fn parsed(text: String) -> Value {
    serde_json::from_str(&text).unwrap()
}

/// Every command, with ids that look like options.
const COMMANDS: [&[&str]; 7] = [
    &["pending"],
    &["approve", "--email", NEWCOMER],
    &["enrollment", "list"],
    &["enrollment", "create", "--email", NEWCOMER],
    &["enrollment", "resend", "-pabc"],
    &["enrollment", "revoke", "-pabc"],
    &["workspace", "list"],
];

#[test]
fn pending_lists_the_accounts_waiting_for_approval() {
    let web = web();
    let dir = signed_in(&web);
    let out = ok(admin(&dir, &["pending"]));
    assert!(!out.contains('\u{1b}'), "{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines[0].starts_with(&format!("{NEWCOMER}  New")), "{out}");
    assert!(lines[0].ends_with("  signed up 2026-12-25"), "{out}");
    assert_eq!(lines[1], "quiet@acme.test  -  signed up 2026-12-24");

    let body = parsed(ok(admin(&dir, &["pending", "--json"])));
    assert_eq!(body["users"][0]["email"], NEWCOMER);
    assert_eq!(body["users"][0]["id"], "user_2");
}

#[test]
fn approve_enrolls_the_account_with_a_default_note() {
    let web = web();
    let dir = signed_in(&web);
    let sent = |args: &[&str]| {
        let out = ok(admin(&dir, args));
        let last = web.take().pop().unwrap();
        assert_eq!(
            (last.method.as_str(), last.path.as_str()),
            ("POST", "/api/v1/admin/enrollments")
        );
        (out, last.json())
    };
    let (out, body) = sent(&["approve", "--email", NEWCOMER]);
    assert_eq!(
        out,
        format!("Enrolled {NEWCOMER} until 2027-01-08\nLink: {LINK}\nNo email was sent: share the link yourself.\n")
    );
    assert_eq!(
        body,
        json!({ "email": NEWCOMER, "note": "Approved self-signup", "notify": true })
    );
    let (_, body) = sent(&[
        "approve",
        "--email",
        NEWCOMER,
        "--note",
        "met at the fair",
        "--no-email",
    ]);
    assert_eq!(
        body,
        json!({ "email": NEWCOMER, "note": "met at the fair", "notify": false })
    );
    let (out, _) = sent(&["--json", "approve", "--email", NEWCOMER]);
    assert_eq!(parsed(out)["link"], LINK);

    assert!(refused(admin(&dir, &["approve"])).contains("--email"));
    assert!(web.take().is_empty());
}

#[test]
fn enrollment_commands() {
    let web = web();
    let dir = signed_in(&web);
    assert_eq!(
        ok(admin(&dir, &["enrollment", "list"])),
        format!("-pabc  {NEWCOMER}  pending  expires 2027-01-08  -\n")
    );
    let body = parsed(ok(admin(&dir, &["enrollment", "list", "--json"])));
    assert_eq!(body["enrollments"][0]["id"], "-pabc");
    web.take();

    let mut args = vec!["enrollment", "create", "--email", NEWCOMER];
    let out = ok(admin(&dir, &args));
    assert!(out.contains(LINK), "{out}");
    assert_eq!(
        web.one().json(),
        json!({ "email": NEWCOMER, "notify": true })
    );
    args.extend(["--note", "met at the fair", "--no-email", "--json"]);
    let body = parsed(ok(admin(&dir, &args)));
    assert_eq!(body["enrollment"]["email"], NEWCOMER);
    assert_eq!(
        web.one().json(),
        json!({ "email": NEWCOMER, "note": "met at the fair", "notify": false })
    );

    let out = ok(admin(&dir, &["enrollment", "resend", "-pabc"]));
    assert_eq!(
        out,
        format!("Enrolled {NEWCOMER} until 2027-01-08\nLink: {LINK}\n")
    );
    let body = parsed(ok(admin(
        &dir,
        &["enrollment", "resend", "-pabc", "--json"],
    )));
    assert_eq!(body["emailed"], true);
    web.take();

    let out = ok(admin(&dir, &["enrollment", "revoke", "-pabc"]));
    assert_eq!(out, "Enrollment revoked.\n");
    assert_eq!(web.one().method, "DELETE");
    let body = parsed(ok(admin(
        &dir,
        &["enrollment", "revoke", "-pabc", "--json"],
    )));
    assert_eq!(body, json!({ "revoked": true }));
    web.take();

    // An id stays one segment of the address.
    refused(admin(&dir, &["enrollment", "revoke", "../workspaces?x"]));
    assert_eq!(
        web.one().path,
        "/api/v1/admin/enrollments/..%2Fworkspaces%3Fx"
    );
}

#[test]
fn workspace_list() {
    let web = web();
    let dir = signed_in(&web);
    assert_eq!(
        ok(admin(&dir, &["workspace", "list"])),
        format!("acme  Acme  members: 3  owners: {EMAIL}, {NEWCOMER}\n")
    );
    let body = parsed(ok(admin(&dir, &["workspace", "list", "--json"])));
    assert_eq!(body["workspaces"][0]["members"], 3);
}

/// One exchange gives a token that later commands reuse, in the store of `gfct`.
#[test]
fn the_sign_in_of_gfct_is_used_and_kept_up_to_date() {
    let web = web();
    let dir = signed_in(&web);
    ok(admin(&dir, &["pending"]));
    let calls = web.take();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0].path, "/api/auth/oauth2/token");
    let root = &hosts(&dir)["hosts"][GATEWAY]["profiles"]["root"];
    assert_eq!(root["refresh_token"], "rt-2");
    assert_eq!(root["api_url"], web.origin);
    ok(admin(&dir, &["pending"]));
    assert_eq!(web.one().path, "/api/v1/admin/pending-users");

    for args in [
        ["pending", "--url", GATEWAY],
        ["pending", "--api-url", &web.origin],
    ] {
        ok(admin(&dir, &args));
    }
    ok(admin_env(
        &dir,
        &["pending"],
        &[("GF_API_URL", &web.origin)],
    ));
    web.take();

    let plain = "http://app.example.test";
    let err = refused(admin(&dir, &["pending", "--api-url", plain]));
    assert!(err.contains("https required"), "{err}");
    let err = refused(admin(&temp_dir(), &["pending"]));
    assert!(err.starts_with("gfct-admin: not signed in"), "{err}");
    assert!(err.contains("gfct auth login"), "{err}");
    assert!(web.take().is_empty());
}

#[test]
fn the_profile_comes_from_the_option_then_the_environment() {
    let web = web();
    let dir = signed_in(&web);
    let member = [("GF_PROFILE", "member")];
    refused(admin(&dir, &["pending", "--profile", "member"]));
    refused(admin_env(&dir, &["pending"], &member));
    ok(admin_env(&dir, &["pending", "-p", "root"], &member));
    let err = refused(admin(&dir, &["pending", "-p", "nobody"]));
    assert!(err.contains("as profile nobody"), "{err}");
}

#[test]
fn every_command_reports_a_refusal() {
    let web = web();
    let dir = signed_in(&web);
    for (profile, error, message) in [
        ("member", "not_found", "not found, or not visible to you"),
        (
            "newcomer",
            "insufficient_scope",
            "the server answered 403 (insufficient_scope)",
        ),
    ] {
        for command in COMMANDS {
            let args = [command, &["--profile", profile]].concat();
            let err = refused(admin(&dir, &args));
            assert_eq!(err, format!("gfct-admin: {message}\n"), "{args:?}");

            let out = admin(&dir, &[&args[..], &["--json"]].concat());
            assert!(!out.status.success(), "{args:?}");
            assert_eq!(
                parsed(stdout(&out)),
                json!({ "error": error, "message": message }),
                "{args:?}"
            );
        }
    }
    let ids = ["enrollment", "revoke", "gone"];
    assert!(refused(admin(&dir, &ids)).contains("not found"));
}
