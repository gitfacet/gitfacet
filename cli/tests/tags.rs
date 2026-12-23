//! `gfct tag list` against a real Smart HTTP Git server that requires sign-in.
#[allow(dead_code)]
#[path = "sync/fixture.rs"]
mod fixture;

use fixture::{git, Fixture};
use serde_json::{json, Value};
use std::process::{Command, Output};
use std::sync::atomic::Ordering::SeqCst;

fn list(f: &Fixture, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gfct"))
        .current_dir(&f.client)
        .envs(
            f.command()
                .get_envs()
                .filter_map(|(k, v)| v.map(|v| (k, v))),
        )
        .args(["tag", "list"])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn lists_the_advertised_tags_and_writes_nothing_locally() {
    let f = Fixture::new();
    let upstream = f.root.join("upstream.git");

    let none = list(&f, &[]);
    assert!(none.status.success());
    assert_eq!(none.stdout, b"No visible tags.\n");

    git(&f.seed, &["tag", "light"]);
    git(&f.seed, &["tag", "-a", "v1.0", "-m", "First release"]);
    git(
        &f.seed,
        &["push", upstream.to_str().unwrap(), "light", "v1.0"],
    );
    let object = git(&f.seed, &["rev-parse", "refs/tags/v1.0"]);

    let found = list(&f, &["--json"]);
    assert!(found.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&found.stdout).unwrap(),
        json!({"version": 1, "tags": [
            {"name": "light", "oid": f.old, "target_oid": f.old, "annotated": false},
            {"name": "v1.0", "oid": object, "target_oid": f.old, "annotated": true},
        ]})
    );
    let short = &f.old[..12];
    assert_eq!(
        String::from_utf8(list(&f, &[]).stdout).unwrap(),
        format!("light  {short}  lightweight\nv1.0   {short}  annotated\n")
    );
    assert_eq!(git(&f.client, &["tag", "--list"]), "");

    // A refusal is an error, never an empty list.
    f.gateway.fetch_status.store(503, SeqCst);
    let failed = list(&f, &["--json"]);
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
}
