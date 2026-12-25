//! `gfct webhook`, `gfct audit-log` and `gfct service-account` against a mock web app: the request
//! each command sends, what it prints, one-time secrets, `--json`, `--csv`, `GF_WORKSPACE`, and
//! `--url` (the GitFacet server) kept apart from `--target-url` (where a webhook delivers).

#[allow(dead_code)]
#[path = "control/fixture.rs"]
mod fixture;

use std::path::PathBuf;
use std::process::Output;

use fixture::{
    answer, gfct_env, jwt, now, ok, refused, stderr, stdout, temp_dir, write_hosts, Answer, Mock,
    Request,
};
use serde_json::{json, Value};

const HOOK: &str = "6f0c1f7e-0000-4000-8000-000000000001";
const DELIVERY: &str = "6f0c1f7e-0000-4000-8000-000000000002";
const REPO: &str = "6f0c1f7e-0000-4000-8000-000000000003";
const SECRET_ID: &str = "6f0c1f7e-0000-4000-8000-000000000004";
const RECEIVER: &str = "https://hooks.acme.test/gitfacet";
const SIGNING_SECRET: &str = "whsec_c2lnbmluZw";
const CLIENT_SECRET: &str = "gfs_Y2xpZW50";
const CSV: &str = "id,action\r\nev_1,\"webhook.created\"\r\n";

/// A web app, and the configuration directory of someone signed in to it.
struct Setup {
    web: Mock,
    token: String,
    dir: PathBuf,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn setup() -> Setup {
    Setup::start(web_app)
}

impl Setup {
    fn start(reply: impl Fn(&Request) -> Answer + Send + 'static) -> Self {
        let web = Mock::start(move |_, r| reply(r));
        let setup = Self {
            token: jwt(
                &format!("{}/api/v1", web.origin),
                now() + 3600,
                "secret-api",
            ),
            web,
            dir: temp_dir(),
        };
        setup.sign_in_to(&["https://git.acme.test"]);
        setup
    }

    /// Stores one profile per gateway, all of them leading to this web app.
    fn sign_in_to(&self, gateways: &[&str]) {
        let origin = &self.web.origin;
        let profile = json!({
            "issuer": format!("{origin}/api/auth"), "client_id": "gfct",
            "token_endpoint": format!("{origin}/api/auth/oauth2/token"),
            "api_url": origin, "api_token": self.token, "api_token_exp": now() + 3600,
        });
        let entry = json!({ "active": "work", "profiles": { "work": profile } });
        let hosts = gateways.iter().map(|g| (g.to_string(), entry.clone()));
        write_hosts(&self.dir, Value::Object(hosts.collect()));
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        gfct_env(&self.dir, args, env, "")
    }

    /// Runs a command in the workspace `acme`.
    fn run(&self, args: &[&str]) -> Output {
        self.run_env(&[args, &["-w", "acme"]].concat(), &[])
    }

    /// Checks the only request since the last call. `path` is under `/api/v1/workspaces`.
    fn sent(&self, method: &str, path: &str, body: Value) {
        let r = self.web.one();
        assert_eq!(r.method, method);
        assert_eq!(r.path, format!("/api/v1/workspaces{path}"));
        assert_eq!(r.authorization, format!("Bearer {}", self.token));
        assert_eq!(r.json(), body, "{method} {path}");
    }
}

/// The answers of the real routes (`web/lib/api-v1-ops.test.ts` checks those).
fn web_app(r: &Request) -> Answer {
    let webhook = json!({
        "id": HOOK, "repo_id": null, "url": RECEIVER, "as_identity": "agent-ci",
        "events": ["push", "ci_run"], "enabled": true, "has_secret": true,
    });
    let delivery = |status: &str, http_status: Value, error: Value| {
        json!({
            "id": DELIVERY, "delivery_id": "d1", "event": "push", "status": status,
            "http_status": http_status, "error": error, "attempted_at": "2026-12-24T10:00:00.000Z",
            "duration_ms": 12,
        })
    };
    let hook = format!("/webhooks/{HOOK}");
    let deliveries = format!("{hook}/deliveries");
    let secrets = format!("/repos/{REPO}/service-accounts/agent-ci/secrets");
    let path = r.path.strip_prefix("/api/v1/workspaces/acme").unwrap_or("");
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    match (r.method.as_str(), path) {
        ("GET", "/webhooks") => answer(200, json!({ "webhooks": [webhook] })),
        ("POST", "/webhooks") => {
            answer(201, json!({ "webhook": webhook, "secret": SIGNING_SECRET }))
        }
        ("GET" | "PATCH", p) if p == hook => answer(200, json!({ "webhook": webhook })),
        ("DELETE", p) if p == hook => answer(200, json!({ "ok": true })),
        ("GET", p) if p == deliveries => answer(
            200,
            json!({ "deliveries": [
                delivery("success", json!(204), Value::Null),
                delivery("failed", Value::Null, json!("address_blocked")),
            ] }),
        ),
        ("POST", p) if p == deliveries => answer(
            200,
            json!({ "delivery": delivery("failed", json!(500), json!("http_error")) }),
        ),
        ("GET", "/audit-log") if query.contains("format=csv") => Answer {
            headers: "X-GitFacet-Next-Cursor: bmV4dA\r\n".into(),
            ..answer(200, json!(CSV))
        },
        ("GET", "/audit-log") => answer(
            200,
            json!({
                "events": [{
                    "id": "ev_1", "actor_id": "user_1", "actor_type": "user", "action": "webhook.created",
                    "resource_type": "webhook", "resource_id": HOOK, "metadata": {}, "ip_hash": null,
                    "created_at": "2026-12-24T10:00:00.000Z",
                }],
                "next_cursor": if query.contains("cursor=") { Value::Null } else { json!("bmV4dA") },
            }),
        ),
        ("GET", p) if p == secrets => answer(
            200,
            json!({ "clientId": "gfc_1", "secrets": [
                { "id": SECRET_ID, "name": "github-actions", "createdBy": "ada@acme.test",
                  "createdAt": "2026-12-01T08:00:00.000Z", "lastUsedAt": "2026-12-24T08:00:00.000Z" },
                { "id": "unused", "name": "spare", "createdBy": "ada@acme.test",
                  "createdAt": "2026-12-02T08:00:00.000Z", "lastUsedAt": null },
            ] }),
        ),
        ("POST", p) if p == secrets => answer(
            201,
            json!({ "clientId": "gfc_1", "secret": CLIENT_SECRET, "info": { "id": SECRET_ID } }),
        ),
        ("DELETE", p) if p == secrets => answer(200, json!({ "ok": true })),
        _ => answer(404, json!({ "error": "not_found" })),
    }
}

#[test]
fn webhooks_are_listed_shown_and_deleted() {
    let s = setup();
    let hook = format!("/acme/webhooks/{HOOK}");

    let out = ok(s.run(&["webhook", "list"]));
    s.sent("GET", "/acme/webhooks", Value::Null);
    assert_eq!(
        out,
        format!("{HOOK}  enabled  {RECEIVER}  push,ci_run  as agent-ci\n")
    );

    let out = ok(s.run(&["webhook", "get", HOOK]));
    s.sent("GET", &hook, Value::Null);
    for part in [
        HOOK,
        RECEIVER,
        "push,ci_run",
        "agent-ci",
        "every repository",
        "enabled",
    ] {
        assert!(out.contains(part), "{part}: {out}");
    }

    let out = ok(s.run(&["webhook", "delete", HOOK]));
    s.sent("DELETE", &hook, Value::Null);
    assert_eq!(out, "Webhook deleted.\n");
}

#[test]
fn creating_a_webhook_prints_its_signing_secret_once() {
    let s = setup();
    let create = [
        "webhook",
        "create",
        "--target-url",
        RECEIVER,
        "--as-identity",
        "agent-ci",
        "--event",
        "push",
        "--event",
        "ci_run",
    ];
    let out = ok(s.run(&create));
    s.sent(
        "POST",
        "/acme/webhooks",
        json!({
            "url": RECEIVER, "as_identity": "agent-ci", "events": ["push", "ci_run"],
            "repo_id": null, "enabled": true,
        }),
    );
    assert_eq!(out.matches(SIGNING_SECRET).count(), 1, "{out}");
    assert!(out.contains("not shown again"), "{out}");

    // Commas work too, and the JSON answer is the server's.
    let args = [
        "webhook",
        "create",
        "--target-url",
        RECEIVER,
        "--as-identity",
        "agent-ci",
        "--event",
        "push,permissions",
        "--repo-id",
        REPO,
        "--disabled",
        "--json",
    ];
    let out: Value = serde_json::from_str(&ok(s.run(&args))).unwrap();
    s.sent(
        "POST",
        "/acme/webhooks",
        json!({
            "url": RECEIVER, "as_identity": "agent-ci", "events": ["push", "permissions"],
            "repo_id": REPO, "enabled": false,
        }),
    );
    assert_eq!(out["secret"], SIGNING_SECRET);
    assert_eq!(out["webhook"]["id"], HOOK);
}

#[test]
fn updating_a_webhook_sends_only_what_changes() {
    let s = setup();
    let other = "https://other.acme.test/in";
    for (flags, body) in [
        (vec!["--target-url", other], json!({ "url": other })),
        (
            vec!["--as-identity", "agent-docs"],
            json!({ "as_identity": "agent-docs" }),
        ),
        (
            vec!["--event", "push", "--event", "branch,pull_request"],
            json!({ "events": ["push", "branch", "pull_request"] }),
        ),
        (vec!["--repo-id", REPO], json!({ "repo_id": REPO })),
        (vec!["--clear-repo"], json!({ "repo_id": null })),
        (vec!["--enable"], json!({ "enabled": true })),
        (
            vec!["--disable", "--clear-repo"],
            json!({ "enabled": false, "repo_id": null }),
        ),
    ] {
        let out = ok(s.run(&[&["webhook", "update", HOOK], flags.as_slice()].concat()));
        s.sent("PATCH", &format!("/acme/webhooks/{HOOK}"), body);
        assert!(out.contains(RECEIVER), "{out}");
    }
}

#[test]
fn deliveries_are_listed_tested_and_sent_again() {
    let s = setup();
    let path = format!("/acme/webhooks/{HOOK}/deliveries");

    let out = ok(s.run(&["webhook", "deliveries", HOOK]));
    s.sent("GET", &path, Value::Null);
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines[0].starts_with(DELIVERY), "{out}");
    assert!(lines[0].ends_with("push  success  HTTP 204"), "{out}");
    assert!(lines[1].ends_with("push  failed  address blocked"), "{out}");

    let out = ok(s.run(&["webhook", "test", HOOK]));
    s.sent("POST", &path, json!({ "action": "test" }));
    assert!(out.contains("failed  HTTP 500"), "{out}");

    ok(s.run(&["webhook", "redeliver", HOOK, DELIVERY]));
    s.sent(
        "POST",
        &path,
        json!({ "action": "redeliver", "id": DELIVERY }),
    );
}

#[test]
fn url_selects_the_server_and_target_url_the_receiver() {
    let s = setup();
    s.sign_in_to(&["https://git.acme.test", "https://git.other.test"]);
    let create = [
        "webhook",
        "create",
        "--target-url",
        RECEIVER,
        "--as-identity",
        "agent-ci",
        "--event",
        "push",
    ];
    let update = ["webhook", "update", HOOK, "--target-url", RECEIVER];
    for args in [create.as_slice(), update.as_slice()] {
        // Two gateways: the receiver's address does not say which one.
        let error = refused(s.run(args));
        assert!(error.contains("specify --url"), "{error}");
        assert!(s.web.take().is_empty());

        ok(s.run(&[args, &["--url", "https://git.other.test"]].concat()));
        assert_eq!(s.web.one().json()["url"], RECEIVER);
    }
    // --url alone is not a receiver.
    let error = refused(s.run(&[
        "webhook",
        "create",
        "--url",
        "https://git.acme.test",
        "--as-identity",
        "agent-ci",
        "--event",
        "push",
    ]));
    assert!(error.contains("--target-url"), "{error}");
}

#[test]
fn mistakes_on_the_command_line_send_nothing() {
    let s = setup();
    let account = ["service-account", "secret", "list", "agent-ci"];
    for (args, expected) in [
        (vec!["webhook", "update", HOOK], "--target-url"),
        (
            vec!["webhook", "update", HOOK, "--enable", "--disable"],
            "cannot be used with",
        ),
        (
            vec!["webhook", "update", HOOK, "--clear-repo", "--repo-id", REPO],
            "cannot be used with",
        ),
        (
            vec!["webhook", "update", HOOK, "--event", "deploy"],
            "pull_request",
        ),
        (
            vec![
                "webhook",
                "create",
                "--target-url",
                RECEIVER,
                "--as-identity",
                "a",
            ],
            "--event",
        ),
        (
            vec!["audit-log", "list", "--csv", "--json"],
            "--csv and --json",
        ),
        (account.to_vec(), "--repo-id"),
    ] {
        let error = refused(s.run(&args));
        assert!(error.contains(expected), "{args:?}: {error}");
    }
    assert!(s.web.take().is_empty());
}

#[test]
fn the_workspace_comes_from_the_flag_else_from_the_environment() {
    let s = setup();
    let env = [("GF_WORKSPACE", "acme")];
    for args in [
        vec!["webhook", "list"],
        vec!["audit-log", "list"],
        vec!["audit-log", "list", "--csv"],
        vec![
            "service-account",
            "secret",
            "list",
            "agent-ci",
            "--repo-id",
            REPO,
        ],
    ] {
        assert!(s.run_env(&args, &env).status.success(), "{args:?}");
        let path = s.web.one().path;
        assert!(path.starts_with("/api/v1/workspaces/acme/"), "{path}");

        let error = refused(s.run_env(&args, &[]));
        assert!(error.contains("GF_WORKSPACE"), "{args:?}: {error}");
        assert!(s.web.take().is_empty());
    }

    // The flag wins, before or after the subcommand, and cannot reach another route.
    for args in [
        ["webhook", "--workspace", "../admin?x", "list"],
        ["webhook", "list", "-w", "../admin?x"],
    ] {
        let error = refused(s.run_env(&args, &env));
        assert!(error.contains("not found"), "{error}");
        s.sent("GET", "/..%2Fadmin%3Fx/webhooks", Value::Null);
    }
}

#[test]
fn the_audit_log_is_filtered_and_read_page_by_page() {
    let s = setup();
    let out = ok(s.run(&["audit-log", "list"]));
    s.sent("GET", "/acme/audit-log", Value::Null);
    assert_eq!(
        out,
        format!(
            "2026-12-24T10:00:00.000Z  user_1  webhook.created  webhook {HOOK}\nNext page: --cursor bmV4dA\n"
        )
    );

    let out = ok(s.run(&[
        "audit-log",
        "list",
        "--action",
        "webhook.created",
        "--actor-id",
        "user_1&limit=9",
        "--resource-type",
        "webhook",
        "--from",
        "2026-12-01",
        "--to",
        "2026-12-24T10:00:00+01:00",
        "--cursor",
        "bmV4dA",
        "--limit",
        "10",
    ]));
    s.sent(
        "GET",
        "/acme/audit-log?action=webhook.created&actor_id=user_1%26limit%3D9&resource_type=webhook\
         &from=2026-12-01&to=2026-12-24T10%3A00%3A00%2B01%3A00&cursor=bmV4dA&limit=10",
        Value::Null,
    );
    assert!(!out.contains("Next page"), "{out}");

    let out: Value = serde_json::from_str(&ok(s.run(&["audit-log", "list", "--json"]))).unwrap();
    assert_eq!(out["events"][0]["id"], "ev_1");
    assert_eq!(out["next_cursor"], "bmV4dA");
}

#[test]
fn csv_is_printed_unchanged_with_the_cursor_apart() {
    let s = setup();
    let out = s.run(&["audit-log", "list", "--action", "webhook.created", "--csv"]);
    s.sent(
        "GET",
        "/acme/audit-log?action=webhook.created&format=csv",
        Value::Null,
    );
    assert!(out.status.success());
    assert_eq!(stdout(&out), CSV);
    assert_eq!(stderr(&out), "Next page: --cursor bmV4dA\n");

    // An error, or a page that is not CSV, never lands in the file.
    let s = Setup::start(|_| answer(403, json!({ "error": "not_admin" })));
    let error = refused(s.run(&["audit-log", "list", "--csv"]));
    assert!(error.contains("only an admin"), "{error}");
    let s = Setup::start(|_| answer(200, json!({})));
    let error = refused(s.run(&["audit-log", "list", "--csv"]));
    assert!(error.contains("expected a CSV file"), "{error}");
}

#[test]
fn service_account_secrets_are_listed_created_and_revoked() {
    let s = setup();
    let path = format!("/acme/repos/{REPO}/service-accounts/agent-ci/secrets");
    let secret = |command: &str, rest: &[&str]| {
        let args = [
            "service-account",
            "secret",
            command,
            "--repo-id",
            REPO,
            "agent-ci",
        ];
        s.run(&[args.as_slice(), rest].concat())
    };

    let out = ok(secret("list", &[]));
    s.sent("GET", &path, Value::Null);
    assert_eq!(
        out,
        format!(
            "Client ID: gfc_1\n\
             {SECRET_ID}  github-actions  created 2026-12-01 by ada@acme.test  last used 2026-12-24\n\
             unused  spare  created 2026-12-02 by ada@acme.test  last used never\n"
        )
    );

    let out = ok(secret("create", &["--name", "github-actions"]));
    s.sent("POST", &path, json!({ "name": "github-actions" }));
    assert!(out.contains("Client ID: gfc_1\n"), "{out}");
    assert_eq!(out.matches(CLIENT_SECRET).count(), 1, "{out}");
    assert!(out.contains("not shown again"), "{out}");

    let out = ok(secret("create", &["--name", "github-actions", "--json"]));
    s.web.take();
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["clientId"], "gfc_1");
    assert_eq!(out["secret"], CLIENT_SECRET);

    let out = ok(secret("revoke", &[SECRET_ID]));
    s.sent("DELETE", &path, json!({ "secretId": SECRET_ID }));
    assert_eq!(out, "Secret revoked.\n");

    // Someone else's account looks like one that does not exist.
    let args = [
        "service-account",
        "secret",
        "list",
        "--repo-id",
        REPO,
        "a/b",
    ];
    let error = refused(s.run(&args));
    s.sent(
        "GET",
        &format!("/acme/repos/{REPO}/service-accounts/a%2Fb/secrets"),
        Value::Null,
    );
    assert!(
        error.contains("not found, or not visible to you"),
        "{error}"
    );
}

#[test]
fn refusals_are_explained_and_kept_in_json() {
    for (status, code, expected) in [
        (400, "invalid_url", "https://"),
        (400, "address_blocked", "private or local"),
        (400, "invalid_request", "refused these values"),
        (401, "unauthenticated", "does not offer that command"),
        (403, "not_admin", "only an admin"),
        (404, "not_found", "not visible to you"),
        (409, "too_many_webhooks", "webhook limit"),
    ] {
        let s = Setup::start(move |_| answer(status, json!({ "error": code })));
        let error = refused(s.run(&["webhook", "list"]));
        assert!(error.contains(expected), "{code}: {error}");

        let out = s.run(&["webhook", "list", "--json"]);
        assert!(!out.status.success());
        let body: Value = serde_json::from_str(&stdout(&out)).unwrap();
        assert_eq!(body["error"], code);
        assert!(body["message"].as_str().unwrap().contains(expected));
    }
}

#[test]
fn text_from_the_server_cannot_control_the_terminal() {
    let s = Setup::start(|_| {
        answer(
            200,
            json!({ "webhooks": [{
                "id": "w1\u{1b}[2J", "url": "https://x.test/\u{7}", "events": ["push\u{1b}]0;x"],
                "as_identity": "a\r\nb", "enabled": false,
            }] }),
        )
    });
    let out = ok(s.run(&["webhook", "list"]));
    assert_eq!(out.lines().count(), 1, "{out:?}");
    assert!(
        !out.trim_end().contains(|c: char| c.is_control()),
        "{out:?}"
    );
}
