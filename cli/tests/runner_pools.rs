//! `gfct runner` against a mock web app: every command, `--json`, `GF_WORKSPACE`, refusals, and what
//! happens to a registration token (alone on standard output, never stored).

#[allow(dead_code)]
#[path = "control/fixture.rs"]
mod fixture;

use std::path::{Path, PathBuf};

use fixture::{
    answer, gfct, gfct_env, hosts, jwt, now, ok, refused, stderr, stdout, temp_dir, write_hosts,
    Answer, Mock, Request, EMAIL,
};
use serde_json::{json, Value};

const POOL: &str = "0b9f6c1e-3f52-4c55-9d0e-2f7f7b0f3a11";
const EMPTY_POOL: &str = "5d1c2f7a-90ab-4a7e-8f21-6f0f4a1d9c22";
const RUNNER: &str = "9a4e7d30-1b2c-4d5e-8f90-a1b2c3d4e5f6";
const TOKEN: &str = "gfrt_mUqJ8h2VxkT0aB3cD4eF5gH6iJ7kL8mN9oP0qR1sT2u";
const KEY: &str = "A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg=";
const EXPIRES: &str = "2027-01-01T01:00:00.000Z";

fn pool() -> Value {
    json!({
        "id": POOL, "workspace_id": "w1", "name": "gpu", "labels": ["gpu", "linux"],
        "encryption_key_id": "00112233aabbccdd", "encryption_public_key_b64": KEY, "created_at": "2026-12-01T00:00:00.000Z",
        "runners": [
            {
                "id": RUNNER, "name": "box\u{1b}[31m 1", "ephemeral": false, "labels": [], "created_at": "2026-12-01T00:00:00.000Z",
                "last_seen_at": "2026-12-24T08:00:00.000Z", "encryption_public_key_b64": KEY, "opens_secrets": true,
            },
            {
                "id": "r2", "name": "vm", "ephemeral": true, "labels": ["gpu"], "created_at": "2026-12-02T00:00:00.000Z",
                "last_seen_at": null, "encryption_public_key_b64": null, "opens_secrets": false,
            },
        ],
    })
}

fn empty_pool() -> Value {
    json!({
        "id": EMPTY_POOL, "workspace_id": "w1", "name": "arm", "labels": ["arm"], "encryption_key_id": null,
        "encryption_public_key_b64": null, "created_at": "2026-12-03T00:00:00.000Z", "runners": [],
    })
}

/// The web app, for an admin of `acme` who is a plain member of `beta` and is not in any other.
fn reply(origin: &str, r: &Request) -> Answer {
    if r.authorization != format!("Bearer {}", api_token(origin)) {
        return answer(401, json!({ "error": "unauthorized" }));
    }
    let Some(path) = r.path.strip_prefix("/api/v1/workspaces/") else {
        return answer(404, json!({ "error": "not_found" }));
    };
    if path.starts_with("beta/") {
        return answer(403, json!({ "error": "not_admin" }));
    }
    let Some(path) = path.strip_prefix("acme/runner-pools") else {
        return answer(404, json!({ "error": "not_found" }));
    };
    let body = r.json();
    let token = json!({
        "registration_token": TOKEN, "ephemeral_only": body["ephemeral_only"], "expires_at": EXPIRES,
    });
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    match (r.method.as_str(), segments.as_slice()) {
        ("GET", []) => answer(200, json!({ "pools": [pool(), empty_pool()] })),
        ("POST", []) if body["name"] == "taken" => answer(
            409,
            json!({ "error": "name_taken", "message": "A pool with this name already exists." }),
        ),
        ("POST", []) => {
            let mut created = empty_pool();
            created["name"] = body["name"].clone();
            created["labels"] = body["labels"].clone();
            let mut answered = token;
            answered["pool"] = created;
            answer(201, answered)
        }
        ("GET", [POOL]) => answer(200, json!({ "pool": pool() })),
        ("GET", [EMPTY_POOL]) => answer(200, json!({ "pool": empty_pool() })),
        ("PATCH", [POOL]) => answer(200, json!({ "pool": pool() })),
        ("DELETE", [POOL]) => answer(200, json!({ "ok": true })),
        ("POST", [POOL, "tokens"]) => answer(201, token),
        ("DELETE", [POOL, "runners", RUNNER]) => answer(200, json!({ "ok": true })),
        _ => answer(404, json!({ "error": "not_found" })),
    }
}

fn api_token(origin: &str) -> String {
    // The same on both sides, whenever they compute it.
    jwt(&format!("{origin}/api/v1"), 4_102_444_800, "secret-api")
}

/// A configuration directory signed in to `web`, under `profile`.
fn signed_in_as(web: &Mock, profile: &str) -> PathBuf {
    let dir = temp_dir();
    write_hosts(
        &dir,
        json!({ &web.origin: { "active": profile, "profiles": { profile: {
            "issuer": format!("{}/api/auth", web.origin), "client_id": "gfct", "email": EMAIL,
            "token_endpoint": format!("{}/api/auth/oauth2/token", web.origin),
            "api_url": web.origin, "api_token": api_token(&web.origin), "api_token_exp": 4_102_444_800_i64,
        } } } }),
    );
    dir
}

fn setup() -> (Mock, PathBuf) {
    let web = Mock::start(reply);
    let dir = signed_in_as(&web, "work");
    (web, dir)
}

/// `gfct runner -w acme <args>`.
fn runner(dir: &Path, args: &[&str]) -> std::process::Output {
    gfct(dir, &[&["runner", "-w", "acme"], args].concat())
}

/// Method and path, after the workspace's `runner-pools`, of the only request made.
fn called(web: &Mock) -> (String, String, Value) {
    let r = web.one();
    let path = r
        .path
        .strip_prefix("/api/v1/workspaces/acme/runner-pools")
        .unwrap_or_else(|| panic!("{}", r.path));
    (r.method.clone(), path.to_string(), r.json())
}

fn call(method: &str, path: String, body: Value) -> (String, String, Value) {
    (method.into(), path, body)
}

#[test]
fn pools_are_listed_and_shown() {
    let (web, dir) = setup();
    assert_eq!(
        ok(runner(&dir, &["pool", "list"])),
        format!(
            "{POOL}  gpu  labels: gpu, linux  runners: 2\n{EMPTY_POOL}  arm  labels: arm  runners: 0\n"
        )
    );
    assert_eq!(called(&web), call("GET", "".into(), Value::Null));

    // Terminal sequences in a name are dropped.
    let runners = format!(
        "{RUNNER}  box[31m 1  last seen 2026-12-24\nr2  vm  single-use  no secrets  only: gpu  never seen\n"
    );
    assert_eq!(
        ok(runner(&dir, &["pool", "get", POOL])),
        format!("{POOL}  gpu  labels: gpu, linux  runners: 2\nEncryption key: 00112233aabbccdd\n{runners}")
    );
    assert_eq!(called(&web), call("GET", format!("/{POOL}"), Value::Null));

    assert_eq!(ok(runner(&dir, &["list", POOL])), runners);
    assert_eq!(called(&web), call("GET", format!("/{POOL}"), Value::Null));

    let out = ok(runner(&dir, &["pool", "get", EMPTY_POOL]));
    assert!(out.contains("No encryption key yet"), "{out}");
    assert!(out.ends_with("No runner registered.\n"), "{out}");
}

#[test]
fn a_created_pool_prints_its_token_alone_and_does_not_store_it() {
    let (web, dir) = setup();
    let before = hosts(&dir);
    let out = runner(
        &dir,
        &[
            "pool",
            "create",
            "--name",
            "gpu",
            "--label",
            "gpu",
            "--label",
            "linux",
            "--encryption-public-key",
            KEY,
            "--ephemeral-only",
        ],
    );
    let notes = stderr(&out);
    // `$(gfct runner pool create ...)` is the token and nothing else.
    assert_eq!(ok(out), format!("{TOKEN}\n"));
    for expected in [
        EMPTY_POOL,
        "gpu, linux",
        "only once",
        EXPIRES,
        "--ephemeral",
    ] {
        assert!(notes.contains(expected), "{expected}: {notes}");
    }
    assert!(!notes.contains(TOKEN), "{notes}");
    assert_eq!(
        called(&web),
        call(
            "POST",
            "".into(),
            json!({ "name": "gpu", "labels": ["gpu", "linux"], "encryption_public_key_b64": KEY, "ephemeral_only": true })
        )
    );

    // Without a label, the pool answers to its own name.
    let out = runner(&dir, &["pool", "create", "--name", "builders"]);
    assert!(!stderr(&out).contains("--ephemeral"), "{}", stderr(&out));
    assert_eq!(ok(out), format!("{TOKEN}\n"));
    assert_eq!(
        called(&web).2,
        json!({ "name": "builders", "labels": ["builders"], "ephemeral_only": false })
    );

    assert_eq!(hosts(&dir), before);
    for file in std::fs::read_dir(&dir).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let text = std::fs::read(&path).unwrap();
            assert!(
                !String::from_utf8_lossy(&text).contains("gfrt_"),
                "{path:?}"
            );
        }
    }
}

#[test]
fn a_new_token_is_printed_alone() {
    let (web, dir) = setup();
    let out = runner(&dir, &["token", "create", POOL]);
    assert!(stderr(&out).contains("only once"), "{}", stderr(&out));
    assert_eq!(ok(out), format!("{TOKEN}\n"));
    let path = format!("/{POOL}/tokens");
    assert_eq!(
        called(&web),
        call("POST", path.clone(), json!({ "ephemeral_only": false }))
    );

    let out = runner(&dir, &["token", "create", POOL, "--ephemeral-only"]);
    assert!(stderr(&out).contains("single-use"), "{}", stderr(&out));
    ok(out);
    assert_eq!(
        called(&web),
        call("POST", path, json!({ "ephemeral_only": true }))
    );
}

#[test]
fn a_pool_is_updated_and_disabled_and_a_runner_revoked() {
    let (web, dir) = setup();
    let out = ok(runner(
        &dir,
        &["pool", "update", POOL, "--label", "gpu", "--label", "linux"],
    ));
    assert_eq!(
        out,
        format!("Updated {POOL}  gpu  labels: gpu, linux  runners: 2\n")
    );
    assert_eq!(
        called(&web),
        call(
            "PATCH",
            format!("/{POOL}"),
            json!({ "labels": ["gpu", "linux"] })
        )
    );
    ok(runner(
        &dir,
        &["pool", "update", POOL, "--encryption-public-key", KEY],
    ));
    assert_eq!(called(&web).2, json!({ "encryption_public_key_b64": KEY }));
    // Nothing to change: refused before any request.
    let err = refused(runner(&dir, &["pool", "update", POOL]));
    assert!(err.contains("--label"), "{err}");
    assert!(web.take().is_empty());

    let out = ok(runner(&dir, &["revoke", POOL, RUNNER]));
    assert_eq!(out, "Runner revoked.\n");
    assert_eq!(
        called(&web),
        call("DELETE", format!("/{POOL}/runners/{RUNNER}"), Value::Null)
    );
    let out = ok(runner(&dir, &["pool", "delete", POOL]));
    assert_eq!(out, "Pool disabled.\n");
    assert_eq!(
        called(&web),
        call("DELETE", format!("/{POOL}"), Value::Null)
    );
}

#[test]
fn json_prints_the_answer_of_every_command() {
    let (_web, dir) = setup();
    let json_of = |args: &[&str]| -> Value {
        let out = runner(&dir, &[args, &["--json"]].concat());
        assert_eq!(stderr(&out), "", "{args:?}");
        serde_json::from_str(&ok(out)).unwrap()
    };
    assert_eq!(
        json_of(&["pool", "list"]),
        json!({ "pools": [pool(), empty_pool()] })
    );
    assert_eq!(json_of(&["pool", "get", POOL]), json!({ "pool": pool() }));
    assert_eq!(
        json_of(&["list", POOL]),
        json!({ "runners": pool()["runners"] })
    );
    let created = json_of(&["pool", "create", "--name", "gpu"]);
    assert_eq!(created["registration_token"], TOKEN);
    assert_eq!(created["expires_at"], EXPIRES);
    assert_eq!(created["ephemeral_only"], false);
    assert_eq!(created["pool"]["id"], EMPTY_POOL);
    assert_eq!(
        json_of(&["token", "create", POOL, "--ephemeral-only"]),
        json!({ "registration_token": TOKEN, "ephemeral_only": true, "expires_at": EXPIRES })
    );
    assert_eq!(
        json_of(&["pool", "update", POOL, "--label", "gpu"]),
        json!({ "pool": pool() })
    );
    assert_eq!(json_of(&["revoke", POOL, RUNNER]), json!({ "ok": true }));
    assert_eq!(json_of(&["pool", "delete", POOL]), json!({ "ok": true }));
}

#[test]
fn the_workspace_comes_from_the_option_then_from_the_environment() {
    let (web, dir) = setup();
    let path = |args: &[&str], env: &[(&str, &str)]| {
        let _ = gfct_env(&dir, args, env, "");
        web.one().path
    };
    let list = ["runner", "pool", "list"];
    let acme = "/api/v1/workspaces/acme/runner-pools";
    assert_eq!(path(&list, &[("GF_WORKSPACE", "acme")]), acme);
    // Accepted anywhere on the command line, and stronger than the environment.
    let args = ["runner", "pool", "list", "--workspace", "acme"];
    assert_eq!(path(&args, &[("GF_WORKSPACE", "beta")]), acme);

    for env in [vec![], vec![("GF_WORKSPACE", "  ")]] {
        let err = refused(gfct_env(&dir, &list, &env, ""));
        assert!(
            err.contains("--workspace") && err.contains("GF_WORKSPACE"),
            "{err}"
        );
    }
    let out = gfct(&dir, &["runner", "pool", "list", "--json"]);
    assert!(!out.status.success());
    let body: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(body["error"], "failed");
    assert!(web.take().is_empty());
}

#[test]
fn the_profile_and_the_web_address_can_be_chosen() {
    let (web, dir) = setup();
    let other = Mock::start(reply);
    let mut both = hosts(&dir)["hosts"].clone();
    both[&other.origin] = hosts(&signed_in_as(&other, "home"))["hosts"][&other.origin].clone();
    write_hosts(&dir, both);
    let err = refused(runner(&dir, &["pool", "list"]));
    assert!(err.contains("--url"), "{err}");
    for option in [
        ["--url", &other.origin],
        ["--api-url", &other.origin],
        ["--profile", "home"],
    ] {
        ok(runner(&dir, &[&["pool", "list"], &option[..]].concat()));
        assert_eq!((web.take().len(), other.take().len()), (0, 1), "{option:?}");
    }
}

#[test]
fn refusals_are_explained() {
    let (web, dir) = setup();
    let err = refused(gfct(&dir, &["runner", "-w", "beta", "pool", "list"]));
    assert!(err.contains("admin"), "{err}");
    let err = refused(gfct(&dir, &["runner", "-w", "gamma", "pool", "list"]));
    assert!(err.contains("not found"), "{err}");
    let err = refused(runner(&dir, &["pool", "create", "--name", "taken"]));
    assert!(err.contains("already exists"), "{err}");
    let out = runner(&dir, &["pool", "create", "--name", "taken", "--json"]);
    assert!(!out.status.success());
    let body: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(
        body,
        json!({ "error": "name_taken", "message": "A pool with this name already exists." })
    );
    web.take();

    // What is typed cannot reach another route.
    refused(gfct(
        &dir,
        &["runner", "-w", "../admin", "pool", "get", "../x"],
    ));
    assert_eq!(
        web.one().path,
        "/api/v1/workspaces/..%2Fadmin/runner-pools/..%2Fx"
    );
    refused(runner(&dir, &["revoke", POOL, "../tokens"]));
    assert_eq!(called(&web).1, format!("/{POOL}/runners/..%2Ftokens"));
}

#[test]
fn an_answer_without_a_token_is_an_error() {
    let web = Mock::start(|_, _| answer(201, json!({ "pool": empty_pool() })));
    let dir = signed_in_as(&web, "work");
    for args in [
        &["pool", "create", "--name", "gpu"][..],
        &["token", "create", POOL],
    ] {
        let err = refused(runner(&dir, args));
        assert!(err.contains("no registration token"), "{err}");
    }
}

#[test]
fn an_expired_sign_in_is_not_used() {
    let (web, dir) = setup();
    let mut stored = hosts(&dir)["hosts"].clone();
    stored[&web.origin]["profiles"]["work"]["api_token_exp"] = json!(now() - 1);
    write_hosts(&dir, stored);
    let err = refused(runner(&dir, &["pool", "list"]));
    assert!(err.contains("expired"), "{err}");
    assert!(web.take().is_empty());
}
