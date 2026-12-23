//! Tags through real Git clients (ADR-031): what each caller sees, fetches and may push.
use super::branch_writes::{denied, Fixture};
use super::*;

const ZERO: &str = "0000000000000000000000000000000000000000";
const CREATE_DENIED: &str =
    "you can only tag a commit you can see and whose changed files you can all write";
const CHANGE_DENIED: &str =
    "only an administrator of the whole repository can move or delete a tag";
const NAME_UNAVAILABLE: &str = "this tag name cannot be used";
const TAGGER: &str = "Release Bot <bot@example.test> 1700000000 +0100";
const SIGNATURE: &str = "-----BEGIN PGP SIGNATURE-----\n\nabc\n-----END PGP SIGNATURE-----\n";

async fn fixture() -> Fixture {
    Fixture::with(|_| {}).await
}

/// Store a raw tag object in `dir` and return its id.
fn tag_object(dir: &Path, object: &str, kind: &str, name: &str, message: &str) -> String {
    let file = dir.join(format!("tag-{}", SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(
        &file,
        format!("object {object}\ntype {kind}\ntag {name}\ntagger {TAGGER}\n\n{message}"),
    )
    .unwrap();
    let id = git(
        dir,
        &[
            "hash-object",
            "-t",
            "tag",
            "-w",
            "--literally",
            file.to_str().unwrap(),
        ],
    );
    std::fs::remove_file(file).unwrap();
    id
}

fn publish_tag(f: &Fixture, name: &str, oid: &str) {
    let target = format!("+{oid}:refs/tags/{name}");
    git(&f.seed, &["push", "-q", f.bare.to_str().unwrap(), &target]);
}

/// `refs/tags/*` lines the gateway advertises to `user`.
fn advertised(f: &Fixture, user: &str) -> BTreeMap<String, String> {
    let url = format!("http://{user}:pw@{}/org/repo.git", f.addr);
    git(f.root.path(), &["ls-remote", "--tags", &url])
        .lines()
        .map(|line| {
            let (oid, name) = line.split_once('\t').unwrap();
            (name.trim_start_matches("refs/tags/").into(), oid.into())
        })
        .collect()
}

fn upstream_tag(f: &Fixture, name: &str) -> Option<String> {
    let name = format!("refs/tags/{name}");
    let out = git_cmd(&f.bare, &["rev-parse", "--verify", "-q", &name]);
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn annotate(dir: &Path, name: &str, target: &str) {
    git(
        dir,
        &[
            "-c",
            "user.name=alice",
            "-c",
            "user.email=alice@users.noreply.gitfacet.com",
            "tag",
            "-a",
            "-m",
            "release notes",
            name,
            target,
        ],
    );
}

async fn want(f: &Fixture, user: &str, oid: &str) -> (StatusCode, String) {
    let response = reqwest::Client::new()
        .post(format!("http://{}/org/repo.git/git-upload-pack", f.addr))
        .header(header::AUTHORIZATION, basic_auth(user, "pw"))
        .header(
            header::CONTENT_TYPE,
            "application/x-git-upload-pack-request",
        )
        .body(upload_want_body(oid))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.bytes().await.unwrap();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clone_receives_visible_tags_and_never_hidden_ones() {
    let f = fixture().await;
    let first = git(&f.seed, &["rev-parse", "HEAD~1"]);
    publish_tag(&f, "v2", &f.main);
    let signed = tag_object(
        &f.seed,
        &first,
        "commit",
        "v1",
        &format!("First\n{SIGNATURE}"),
    );
    publish_tag(&f, "v1", &signed);
    let hidden = commit_files(&f.seed, &[("secret/flag.txt", Some("v2"))], "hidden change");
    f.publish("main");
    publish_tag(&f, "hidden", &hidden);
    let hidden_note = tag_object(&f.seed, &hidden, "commit", "hidden-note", "secret plan\n");
    publish_tag(&f, "hidden-note", &hidden_note);
    let blob = git(&f.seed, &["rev-parse", "HEAD:public/readme.txt"]);
    publish_tag(&f, "blob", &blob);
    let blob_note = tag_object(&f.seed, &blob, "blob", "blob-note", "a file\n");
    publish_tag(&f, "blob-note", &blob_note);
    let tree = git(&f.seed, &["rev-parse", "HEAD^{tree}"]);
    publish_tag(&f, "tree", &tree);
    let orphan = git(
        &f.seed,
        &[
            "-c",
            "user.name=X",
            "-c",
            "user.email=x@example.test",
            "commit-tree",
            "-m",
            "orphan",
            &tree,
        ],
    );
    publish_tag(&f, "orphan", &orphan);

    let alice = f.clone_as("alice");
    assert_eq!(git(&alice, &["tag"]), "v1\nv2");
    git(&alice, &["fsck", "--strict"]);
    assert_eq!(
        git(&alice, &["rev-parse", "v2"]),
        git(&alice, &["rev-parse", "origin/main"])
    );
    let facet = git(&alice, &["rev-parse", "HEAD~1"]);
    assert_eq!(
        git(&alice, &["cat-file", "tag", "v1"]),
        format!("object {facet}\ntype commit\ntag v1\ntagger {TAGGER}\n\nFirst")
    );
    let seen = advertised(&f, "alice");
    assert_eq!(
        seen.keys().map(String::as_str).collect::<Vec<_>>(),
        ["v1", "v1^{}", "v2"]
    );
    assert_eq!(seen["v1^{}"], facet);
    assert_eq!(advertised(&f, "alice"), seen);

    // A hidden object is refused exactly like one that does not exist.
    let missing = want(&f, "alice", &"9".repeat(40)).await;
    assert_eq!(missing.0, StatusCode::FORBIDDEN);
    for oid in [
        &hidden,
        &hidden_note,
        &blob,
        &blob_note,
        &orphan,
        &signed,
        &first,
    ] {
        assert_eq!(want(&f, "alice", oid).await, missing, "{oid}");
    }
    assert_eq!(want(&f, "alice", &seen["v1"]).await.0, StatusCode::OK);
    assert_eq!(want(&f, "alice", &facet).await.0, StatusCode::FORBIDDEN);

    // The administrator sees the hidden commit's tags, rewritten the same way.
    let admin = f.clone_as("admin");
    assert_eq!(git(&admin, &["tag"]), "hidden\nhidden-note\nv1\nv2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_follows_new_tags_and_drops_revoked_ones() {
    let f = fixture().await;
    let alice = f.clone_as("alice");
    let note = tag_object(&f.seed, &f.main, "commit", "v2", "Second\n");
    publish_tag(&f, "v2", &note);
    git(&alice, &["fetch", "-q", "--tags"]);
    assert_eq!(git(&alice, &["tag", "-n"]), "v2              Second");

    commit_files(
        &f.seed,
        &[(
            "public/.permissions",
            Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n"),
        )],
        "revoke alice",
    );
    f.publish("main");
    let url = format!("http://alice:pw@{}/org/repo.git", f.addr);
    let after = git_cmd(f.root.path(), &["ls-remote", &url]);
    assert!(!String::from_utf8_lossy(&after.stdout).contains("v2"));
    assert_eq!(advertised(&f, "admin").len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writers_create_tags_only_on_commits_they_could_have_written() {
    let f = fixture().await;
    // The visible tip is also inherited by a later hidden commit.
    let hidden = commit_files(&f.seed, &[("secret/flag.txt", Some("v2"))], "hidden change");
    f.publish("main");
    let alice = f.clone_as("alice");
    git(&alice, &["push", "origin", "HEAD:refs/tags/light"]);
    assert_eq!(upstream_tag(&f, "light").unwrap(), f.main);
    annotate(&alice, "noted", "HEAD");
    git(&alice, &["push", "origin", "noted"]);
    let upstream = git(&f.bare, &["cat-file", "tag", "noted"]);
    assert!(upstream.starts_with(&format!("object {}\ntype commit\ntag noted\n", f.main)));
    assert!(upstream.contains("tagger alice <alice@users.noreply.gitfacet.com>"));
    assert!(upstream.ends_with("release notes"));
    // What was pushed is exactly what is read back.
    assert_eq!(
        advertised(&f, "alice")["noted"],
        git(&alice, &["rev-parse", "noted"])
    );

    let signed = tag_object(
        &alice,
        &git(&alice, &["rev-parse", "HEAD"]),
        "commit",
        "signed",
        &format!("Signed\n{SIGNATURE}"),
    );
    git(&alice, &["update-ref", "refs/tags/signed", &signed]);
    let out = git_cmd(&alice, &["push", "origin", "signed"]);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && text.contains("signature of this tag was removed"),
        "{text}"
    );
    assert!(!git(&f.bare, &["cat-file", "tag", "signed"]).contains("PGP"));
    assert!(
        text.contains("recorded with your authenticated identity"),
        "{text}"
    );

    // The first commit also changed files Alice cannot write. Same answer as for commits she
    // cannot see, or that do not exist.
    denied(
        &alice,
        &["push", "origin", "HEAD~1:refs/tags/first"],
        CREATE_DENIED,
    );
    let empty = pack_revs(&alice, "");
    let mut answers = BTreeSet::new();
    for oid in [hidden.as_str(), &f.main, &"9".repeat(40)] {
        let (status, text) =
            send_raw_ref(f.addr, "alice", "refs/tags/x", &[], ZERO, oid, &empty).await;
        // The capacity notice of the instance comes at most once an hour, whatever the push.
        let text = text.replace(
            "0051\u{2}git-acl: repository outside the declared envelope: durations not guaranteed\n",
            "",
        );
        answers.insert((status, text));
    }
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert!(answers.first().unwrap().1.contains(CREATE_DENIED));
    let bob = f.clone_as("bob");
    denied(
        &bob,
        &["push", "origin", "HEAD~1:refs/tags/bob"],
        CREATE_DENIED,
    );
    git(&bob, &["push", "origin", "HEAD:refs/tags/bob"]);
    assert_eq!(upstream_tag(&f, "bob").unwrap(), hidden);
    for name in ["first", "x"] {
        assert_eq!(upstream_tag(&f, name), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_root_administrator_moves_or_deletes_tags() {
    let f = fixture().await;
    publish_tag(&f, "v2", &f.main);
    let hidden = commit_files(&f.seed, &[("secret/flag.txt", Some("v2"))], "hidden change");
    f.publish("main");
    publish_tag(&f, "hidden", &hidden);
    let alice = f.clone_as("alice");
    denied(&alice, &["push", "origin", ":refs/tags/v2"], CHANGE_DENIED);
    denied(
        &alice,
        &["push", "-f", "origin", "HEAD~1:refs/tags/v2"],
        CHANGE_DENIED,
    );
    // A hidden tag and a missing one get the same answer.
    let tip = git(&alice, &["rev-parse", "HEAD"]);
    let empty = pack_revs(&alice, "");
    for old in [hidden.as_str(), &"9".repeat(40)] {
        let (_, text) =
            send_raw_ref(f.addr, "alice", "refs/tags/hidden", &[], old, &tip, &empty).await;
        assert!(text.contains(CHANGE_DENIED), "{text}");
    }
    assert_eq!(upstream_tag(&f, "v2").unwrap(), f.main);

    let admin = f.clone_as("admin");
    let first = git(&f.seed, &["rev-parse", "HEAD~2"]);
    git(&admin, &["push", "-f", "origin", "HEAD~2:refs/tags/v2"]);
    assert_eq!(upstream_tag(&f, "v2").unwrap(), first);
    // A stale old value is refused, whatever the administrator asks.
    let tip = git(&admin, &["rev-parse", "HEAD"]);
    let stale = git(&admin, &["rev-parse", "HEAD~1"]);
    for new in [tip.as_str(), ZERO] {
        let pack: &[u8] = if new == ZERO { b"" } else { &empty };
        let (_, text) = send_raw_ref(f.addr, "admin", "refs/tags/v2", &[], &stale, new, pack).await;
        assert!(text.contains("the tag changed or does not exist"), "{text}");
    }
    assert_eq!(upstream_tag(&f, "v2").unwrap(), first);
    git(&admin, &["push", "origin", ":refs/tags/v2"]);
    assert_eq!(upstream_tag(&f, "v2"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tag_names_and_objects_are_strict() {
    let f = fixture().await;
    let hidden = commit_files(&f.seed, &[("secret/flag.txt", Some("v2"))], "hidden change");
    f.publish("main");
    publish_tag(&f, "hidden", &hidden);
    publish_tag(&f, "shown", &f.main);
    let alice = f.clone_as("alice");
    let tip = git(&alice, &["rev-parse", "HEAD"]);
    let empty = pack_revs(&alice, "");
    let push = |name: &'static str, oid: String, pack: Vec<u8>| {
        let addr = f.addr;
        async move {
            send_raw_ref(addr, "alice", name, &[], ZERO, &oid, &pack)
                .await
                .1
        }
    };
    for name in ["refs/tags/hidden", "refs/tags/shown", "refs/tags/hidden/a"] {
        let text = push(name, tip.clone(), empty.clone()).await;
        assert!(text.contains(NAME_UNAVAILABLE), "{name}: {text}");
    }
    // Someone who may not tag the commit does not learn that the name is taken.
    denied(
        &alice,
        &["push", "origin", "HEAD~1:refs/tags/hidden"],
        CREATE_DENIED,
    );
    for name in [
        "refs/notes/a",
        "refs/tags/a..b",
        "refs/tags/a.lock",
        "refs/tags/a\u{1}",
    ] {
        let text = push(name, tip.clone(), empty.clone()).await;
        assert!(text.contains("only a single valid"), "{name}: {text}");
    }

    let tree = git(&alice, &["rev-parse", "HEAD^{tree}"]);
    let inner = tag_object(&alice, &tip, "commit", "bad", "inner\n");
    let long = "x".repeat(65 * 1024);
    for (what, object) in [
        (
            "other name",
            tag_object(&alice, &tip, "commit", "other", "m\n"),
        ),
        ("tree", tag_object(&alice, &tree, "tree", "bad", "m\n")),
        ("nested", tag_object(&alice, &inner, "tag", "bad", "m\n")),
        (
            "long message",
            tag_object(&alice, &tip, "commit", "bad", &long),
        ),
    ] {
        let pack = pack_revs(&alice, &format!("{object}\n^{tip}\n^{inner}\n"));
        let text = push("refs/tags/bad", object, pack).await;
        assert!(text.contains(": format: "), "{what}: {text}");
    }
    let good = tag_object(&alice, &tip, "commit", "bad", "m\n");
    let pack = pack_revs(&alice, &format!("{good}\n{tree}\n"));
    let text = push("refs/tags/bad", good, pack).await;
    assert!(text.contains("more than the tag itself"), "{text}");
    assert_eq!(upstream_tag(&f, "bad"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tag_limit_stops_creation_then_hides_every_tag() {
    let f = Fixture::with(|cfg| cfg.limits.max_tags = 1).await;
    let alice = f.clone_as("alice");
    git(&alice, &["push", "origin", "HEAD:refs/tags/one"]);
    denied(
        &alice,
        &["push", "origin", "HEAD:refs/tags/two"],
        "tag limit reached",
    );
    assert_eq!(advertised(&f, "alice").len(), 1);
    publish_tag(&f, "two", &f.main);
    assert!(advertised(&f, "alice").is_empty());
    // Branches stay available.
    git(&alice, &["fetch", "-q", "origin", "main"]);
}

/// Delete the part of the `f2m` or `m2f` mapping that holds `commit`.
fn damage_mapping(f: &Fixture, mapping: &str, commit: &str) {
    let facets = f.root.path().join("cache/default/org/repo/facets.git");
    let pattern = format!("refs/facets-meta/*/{mapping}");
    let root = git(&facets, &["for-each-ref", "--format=%(refname)", &pattern]);
    let part = git(&facets, &["rev-parse", &format!("{root}:{}", &commit[..2])]);
    let (dir, file) = part.split_at(2);
    std::fs::remove_file(facets.join("objects").join(dir).join(file)).unwrap();
}

/// Only tags need these parts, so the damage is found after the check at the start of a request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_mapping_met_by_a_tag_is_rebuilt_for_the_next_request() {
    let f = fixture().await;
    let alice = f.clone_as("alice");
    let first = git(&f.seed, &["rev-parse", "HEAD~1"]);
    publish_tag(&f, "v1", &first);
    let served = advertised(&f, "alice");
    assert_eq!(served.len(), 1);

    damage_mapping(&f, "m2f", &first);
    assert!(advertised(&f, "alice").is_empty());
    assert_eq!(advertised(&f, "alice"), served);

    damage_mapping(&f, "f2m", &git(&alice, &["rev-parse", "HEAD"]));
    let push = ["push", "-q", "origin", "HEAD:refs/tags/v2"];
    assert!(!git_cmd(&alice, &push).status.success());
    assert_eq!(upstream_tag(&f, "v2"), None);
    git(&alice, &push);
}
