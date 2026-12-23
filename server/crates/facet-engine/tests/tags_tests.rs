//! Tag visibility and rewriting (ADR-031) against real Git repositories.

use gitacl_core::{
    FacetKey, FacetPeriods, Oid, PeriodRule, ProjectRequest, ProjectionMode, Sha256,
};
use gitfacet_engine::{
    layout::{FacetRepository, MainRepository},
    periods_codec,
    sync::SyncOptions,
    tags::{self, ProjectedTag, TagObject, VisibleHead},
    EngineConfig,
};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str]) -> String {
    git_input(dir, args, b"")
}

fn git_input(dir: &Path, args: &[&str], input: &[u8]) -> String {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Tess")
        .env("GIT_AUTHOR_EMAIL", "tess@example.test")
        .env("GIT_COMMITTER_NAME", "Tess")
        .env("GIT_COMMITTER_EMAIL", "tess@example.test")
        .env("GIT_COMMITTER_DATE", "1700000000 +0100")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn oid(hex: &str) -> Oid {
    Oid::from_hex(hex).unwrap()
}

fn periods(dirs: &[&str]) -> FacetPeriods {
    let rule = PeriodRule {
        rule_id: Sha256([7; 32]),
        start_main: None,
        include_dirs: dirs.iter().map(|dir| dir.to_string()).collect(),
        include_files: Vec::new(),
        exclude_paths: Vec::new(),
        history_no_splice: false,
    };
    let (canonical_blob, filter_hash) = periods_codec::encode(std::slice::from_ref(&rule));
    FacetPeriods {
        rules: vec![rule],
        canonical_blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash,
    }
}

/// An upstream repository (`work`) with its synchronized `main.git` and `facets.git`.
struct Fixture {
    dir: tempfile::TempDir,
    main: MainRepository,
    facets: FacetRepository,
    work: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
        let facets = FacetRepository::new(&main).unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        Self {
            dir,
            main,
            facets,
            work,
        }
    }

    fn commit(&self, file: &str, text: &str) -> Oid {
        let path = self.work.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "-q", "-m", text]);
        self.head()
    }

    fn head(&self) -> Oid {
        oid(&git(&self.work, &["rev-parse", "HEAD"]))
    }

    fn sync(&self) {
        git(
            &self.work,
            &[
                "push",
                "-q",
                "-f",
                self.main.path().to_str().unwrap(),
                "refs/heads/*:refs/heads/*",
            ],
        );
    }

    fn project(&self, branch: &str, periods: &FacetPeriods) -> VisibleHead {
        self.sync();
        let upstream = oid(&git(&self.work, &["rev-parse", branch]));
        let outcome = gitfacet_engine::project::project_facet(
            &EngineConfig {
                cache_root: self.dir.path().join("cache"),
                ..EngineConfig::default()
            },
            &self.main,
            &self.facets,
            ProjectRequest {
                key: FacetKey {
                    repo: gitacl_core::TenantContext {
                        id: "tenant".into(),
                        repo: "org/repo".into(),
                        branch: "main".into(),
                    }
                    .cache_key(),
                    filter_hash: periods.filter_hash,
                },
                branch: branch.into(),
                target_head: upstream,
                periods: periods.clone(),
                checkpoint: None,
                mode: ProjectionMode::Incremental,
            },
        )
        .unwrap();
        VisibleHead {
            upstream,
            facet: outcome.facet_tip.unwrap(),
        }
    }

    fn url(&self) -> String {
        format!("file://{}", self.work.display())
    }

    /// List, filter, fetch and rewrite, the way the gateway does.
    async fn tags(&self, periods: &FacetPeriods, heads: &[VisibleHead]) -> Vec<ProjectedTag> {
        let options = SyncOptions {
            allow_local_file_protocol: true,
            ..SyncOptions::default()
        };
        let listed = tags::list_remote(&self.url(), &options).await.unwrap();
        let objects: BTreeSet<Oid> = listed
            .iter()
            .filter(|tag| tag.peeled.is_some())
            .map(|tag| tag.oid)
            .collect();
        let visible = tags::visible_tags(
            self.main.path(),
            self.facets.path(),
            &periods.filter_hash,
            heads,
            listed,
        )
        .unwrap();
        let missing = tags::missing_tag_objects(self.main.path(), &visible).unwrap();
        tags::fetch_tag_objects(&self.main, &self.url(), &options, &missing, &objects)
            .await
            .unwrap();
        tags::project_tags(self.main.path(), visible).unwrap()
    }
}

fn names(tags: &[ProjectedTag]) -> Vec<&str> {
    tags.iter().map(|tag| tag.name.as_str()).collect()
}

#[tokio::test]
async fn tags_on_hidden_orphan_or_non_commit_targets_are_never_visible() {
    let f = Fixture::new();
    f.commit("public/a", "one");
    git(&f.work, &["tag", "visible"]);
    f.commit("secret/a", "hidden");
    git(&f.work, &["tag", "hidden-light"]);
    git(&f.work, &["tag", "-a", "hidden-note", "-m", "secret plan"]);
    git(&f.work, &["commit", "-q", "--allow-empty", "-m", "empty"]);
    git(&f.work, &["tag", "empty"]);
    git(&f.work, &["tag", "blob", "HEAD:public/a"]);
    git(&f.work, &["tag", "tree", "HEAD^{tree}"]);
    git(
        &f.work,
        &["tag", "-a", "blob-note", "-m", "blob", "HEAD:public/a"],
    );
    f.commit("public/b", "two");
    git(&f.work, &["checkout", "-q", "--orphan", "lost"]);
    git(&f.work, &["commit", "-q", "-m", "orphan"]);
    git(&f.work, &["tag", "orphan"]);
    git(&f.work, &["tag", "-a", "orphan-note", "-m", "orphan"]);
    git(&f.work, &["checkout", "-q", "main"]);
    // The orphan commit is known locally: only reachability keeps its tags out.
    f.sync();
    git(&f.work, &["branch", "-D", "-q", "lost"]);

    let periods = periods(&["public"]);
    let head = f.project("main", &periods);
    assert_eq!(names(&f.tags(&periods, &[head]).await), ["visible"]);
    // No hidden tag object was copied into the local repository either.
    assert_eq!(git(f.main.path(), &["for-each-ref", "refs/gitfacet"]), "");
    assert!(f.tags(&periods, &[]).await.is_empty());
}

#[tokio::test]
async fn annotated_tags_are_rewritten_deterministically_without_their_signature() {
    let f = Fixture::new();
    f.commit("secret/a", "hidden");
    let target = f.commit("public/a", "one");
    for (name, block) in [
        ("pgp", "PGP SIGNATURE"),
        ("ssh", "SSH SIGNATURE"),
        ("x509", "SIGNED MESSAGE"),
        ("plain", ""),
    ] {
        let signature = if block.is_empty() {
            String::new()
        } else {
            format!("-----BEGIN {block}-----\n\nabc=\n-----END {block}-----\n")
        };
        let raw = format!(
            "object {target}\ntype commit\ntag {name}\ntagger Rémi <remi@example.test> 1700000000 +0200\n\nRelease é\n\nDetails.\n{signature}"
        );
        let object = git_input(
            &f.work,
            &["hash-object", "-t", "tag", "-w", "--stdin"],
            raw.as_bytes(),
        );
        git(
            &f.work,
            &["update-ref", &format!("refs/tags/{name}"), &object],
        );
    }
    git(&f.work, &["tag", "-a", "nested", "-m", "outer", "plain"]);

    let periods = periods(&["public"]);
    let head = f.project("main", &periods);
    let first = f.tags(&periods, &[head]).await;
    assert_eq!(names(&first), ["nested", "pgp", "plain", "ssh", "x509"]);
    assert_eq!(first, f.tags(&periods, &[head]).await);
    for tag in &first {
        assert!(tag.annotated());
        assert_eq!(tag.target, head.facet);
        assert_ne!(tag.oid, tag.upstream);
        let body = tag.object.as_deref().unwrap();
        let message = if tag.name == "nested" {
            "outer\n"
        } else {
            "Release é\n\nDetails.\n"
        };
        let tagger = if tag.name == "nested" {
            "Tess <tess@example.test> 1700000000 +0100"
        } else {
            "Rémi <remi@example.test> 1700000000 +0200"
        };
        assert_eq!(
            String::from_utf8_lossy(body),
            format!(
                "object {}\ntype commit\ntag {}\ntagger {tagger}\n\n{message}",
                head.facet, tag.name
            )
        );
        // Git agrees that this is a valid tag object with this id.
        assert_eq!(
            git_input(&f.work, &["hash-object", "-t", "tag", "--stdin"], body),
            tag.oid.to_hex()
        );
    }
    // A deleted tag drops its private object ref at the next synchronization.
    git(&f.work, &["tag", "-d", "pgp"]);
    f.tags(&periods, &[head]).await;
    assert_eq!(
        git(f.main.path(), &["for-each-ref", "refs/gitfacet"])
            .lines()
            .count(),
        4
    );
}

#[tokio::test]
async fn an_oversized_tag_message_hides_the_tag() {
    let f = Fixture::new();
    let target = f.commit("public/a", "one");
    for (name, length) in [("fits", 64 * 1024), ("too-long", 64 * 1024 + 1)] {
        let raw = format!(
            "object {target}\ntype commit\ntag {name}\ntagger T <t@example.test> 1 +0000\n\n{}",
            "x".repeat(length)
        );
        let object = git_input(
            &f.work,
            &["hash-object", "-t", "tag", "-w", "--stdin"],
            raw.as_bytes(),
        );
        git(
            &f.work,
            &["update-ref", &format!("refs/tags/{name}"), &object],
        );
    }
    let periods = periods(&["public"]);
    let head = f.project("main", &periods);
    assert_eq!(names(&f.tags(&periods, &[head]).await), ["fits"]);
}

#[tokio::test]
async fn a_tag_on_a_merge_follows_what_the_merge_brought_to_the_first_parent() {
    let f = Fixture::new();
    f.commit("public/a", "one");
    for (branch, file) in [("feature", "public/b"), ("private", "secret/b")] {
        git(&f.work, &["checkout", "-q", "-b", branch]);
        f.commit(file, branch);
        git(&f.work, &["checkout", "-q", "main"]);
        git(&f.work, &["merge", "-q", "--no-ff", "-m", branch, branch]);
        git(&f.work, &["tag", &format!("after-{branch}")]);
        git(&f.work, &["branch", "-q", "-D", branch]);
    }
    let periods = periods(&["public"]);
    let head = f.project("main", &periods);
    assert_eq!(names(&f.tags(&periods, &[head]).await), ["after-feature"]);
}

#[tokio::test]
async fn projecting_another_branch_keeps_tags_that_only_main_reaches() {
    let f = Fixture::new();
    f.commit("public/a", "one");
    git(&f.work, &["branch", "feature"]);
    f.commit("public/a", "two");
    git(&f.work, &["tag", "v2"]);
    f.commit("public/a", "three");
    let periods = periods(&["public"]);
    let main = f.project("main", &periods);
    assert_eq!(names(&f.tags(&periods, &[main]).await), ["v2"]);

    git(&f.work, &["checkout", "-q", "feature"]);
    f.commit("public/b", "feature");
    let feature = f.project("feature", &periods);
    assert_eq!(names(&f.tags(&periods, &[main, feature]).await), ["v2"]);

    // The same holds after the branch is rewritten, which also starts from no checkpoint.
    git(&f.work, &["reset", "-q", "--hard", "HEAD~1"]);
    f.commit("public/b", "rewritten");
    git(&f.work, &["tag", "on-feature"]);
    let feature = f.project("feature", &periods);
    assert_eq!(
        names(&f.tags(&periods, &[main, feature]).await),
        ["on-feature", "v2"]
    );
    // A tag that only a branch reaches disappears with the branch.
    assert_eq!(names(&f.tags(&periods, &[main]).await), ["v2"]);
}

#[test]
fn tag_objects_are_parsed_strictly() {
    let commit = "a".repeat(40);
    let raw = |tagger: &str| {
        format!("object {commit}\ntype commit\ntag v1\n{tagger}\nmessage\n").into_bytes()
    };
    let ok = TagObject::parse(&raw("tagger A B <a@b> 1700000000 +0000\n")).unwrap();
    assert_eq!(ok.tagger.as_deref(), Some("A B <a@b> 1700000000 +0000"));
    assert_eq!(ok.message, b"message\n");
    // Very old tags have no tagger.
    assert_eq!(TagObject::parse(&raw("")).unwrap().tagger, None);
    for bad in [
        "tagger A <a@b>\n",
        "tagger A <a@b> x +0000\n",
        "tagger A <a@b> 1 0000\n",
        "tagger A a@b 1 +0000\n",
        "tagger A <a@b> 1 +0000\u{0}\n",
    ] {
        assert_eq!(TagObject::parse(&raw(bad)), None, "{bad:?}");
    }
    assert_eq!(TagObject::parse(b"type commit\n\n"), None);
    assert_eq!(TagObject::parse(b""), None);
}

#[test]
fn tag_names_follow_check_ref_format() {
    for good in ["v1", "v1.2.3", "release/2026-12", "é"] {
        assert!(tags::valid_tag_name(good), "{good}");
    }
    for bad in [
        "",
        "-v1",
        "a..b",
        "a.lock",
        "a/b.lock/c",
        ".a",
        "a/.b",
        "a//b",
        "/a",
        "a/",
        "a.",
        "a b",
        "a~1",
        "a^{}",
        "a:b",
        "a?b",
        "a*b",
        "a[b",
        "a\\b",
        "a@{b",
        "@",
        "HEAD",
        "a\u{7f}b",
        "a\nb",
    ] {
        assert!(!tags::valid_tag_name(bad), "{bad:?}");
    }
}
