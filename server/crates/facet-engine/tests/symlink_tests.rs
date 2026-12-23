//! Symbolic links in projected, replayed and read facets (ADR-029).

use gitacl_core::{
    FacetKey, FacetPeriods, FanoutRequest, FanoutTarget, Oid, PeriodRule, ProjectRequest,
    ProjectionMode, ReplayCommitInput, ReplayRequest, Sha256, TenantContext,
};
use gitacl_core::{FacetStore, ProjectOutcome};
use gitfacet_engine::{
    layout::{FacetRepository, MainRepository},
    periods_codec, project, read, replay, EngineConfig, FacetEngine,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ON: &str = "version: 2\nsymlinks: intra-facet\ngrants:\n  root: admin\n";
const OFF: &str = "version: 2\ngrants:\n  root: admin\n";

struct Fixture {
    dir: tempfile::TempDir,
    main: MainRepository,
    facets: FacetRepository,
    work: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

impl Fixture {
    fn new(root_permissions: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
        let facets = FacetRepository::new(&main).unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["config", "user.name", "tests"]);
        git(&work, &["config", "user.email", "tests@example.invalid"]);
        let f = Self {
            dir,
            main,
            facets,
            work,
        };
        f.file(".permissions", root_permissions);
        f
    }

    fn file(&self, path: &str, text: &str) {
        let full = self.work.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn link(&self, path: &str, target: &str) {
        let full = self.work.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&full);
        std::os::unix::fs::symlink(target, full).unwrap();
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.work.join(path)).unwrap();
    }

    fn commit(&self) -> Oid {
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "-qm", "change", "--allow-empty"]);
        git(
            &self.work,
            &["push", "-q", self.main.path().to_str().unwrap(), "main"],
        );
        Oid::from_hex(git(&self.work, &["rev-parse", "HEAD"]).trim()).unwrap()
    }

    fn config(&self) -> EngineConfig {
        EngineConfig {
            cache_root: self.dir.path().join("cache"),
            ..EngineConfig::default()
        }
    }

    fn project(&self, head: Oid, periods: &FacetPeriods, mode: ProjectionMode) -> ProjectOutcome {
        project::project_facet(
            &self.config(),
            &self.main,
            &self.facets,
            ProjectRequest {
                key: key(periods),
                branch: "main".into(),
                target_head: head,
                periods: periods.clone(),
                checkpoint: None,
                mode,
            },
        )
        .unwrap()
    }

    /// Path → mode and object id of everything the facet serves at `head`.
    fn facet(&self, head: Oid, periods: &FacetPeriods) -> BTreeMap<String, String> {
        let tip = self
            .project(head, periods, ProjectionMode::Rebuild)
            .facet_tip
            .unwrap();
        listing(self.facets.path(), &tip.to_hex())
    }
}

fn listing(repo: &Path, commit: &str) -> BTreeMap<String, String> {
    git(repo, &["ls-tree", "-r", "-z", commit])
        .split_terminator('\0')
        .map(|row| {
            let (meta, path) = row.split_once('\t').unwrap();
            let mut meta = meta.split(' ');
            let mode = meta.next().unwrap();
            (path.to_string(), format!("{mode} {}", meta.nth(1).unwrap()))
        })
        .collect()
}

fn links(listing: &BTreeMap<String, String>) -> Vec<&str> {
    listing
        .iter()
        .filter(|(_, entry)| entry.starts_with("120000 "))
        .map(|(path, _)| path.as_str())
        .collect()
}

fn rule(dirs: &[&str], exclude: &[&str]) -> PeriodRule {
    PeriodRule {
        rule_id: Sha256([7; 32]),
        start_main: None,
        include_dirs: dirs.iter().map(|s| s.to_string()).collect(),
        include_files: vec![],
        exclude_paths: exclude.iter().map(|s| s.to_string()).collect(),
        history_no_splice: false,
    }
}

fn periods(rules: Vec<PeriodRule>) -> FacetPeriods {
    let (canonical_blob, filter_hash) = periods_codec::encode(&rules);
    FacetPeriods {
        rules,
        canonical_blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash,
    }
}

fn everything() -> FacetPeriods {
    periods(vec![rule(&[""], &[])])
}

fn key(periods: &FacetPeriods) -> FacetKey {
    FacetKey {
        repo: TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        }
        .cache_key(),
        filter_hash: periods.filter_hash,
    }
}

#[test]
fn symlink_is_projected_only_with_the_root_opt_in() {
    for (root, served) in [
        (ON, true),
        (OFF, false),
        ("version: 2\nsymlinks: forbid\n", false),
        ("version: 2\nsymlinks: Intra-Facet\n", false),
        ("version: 2\nsymlinks: intra-facet\nunknown: 1\n", false),
        ("version: 1\nsymlinks: intra-facet\n", false),
    ] {
        let f = Fixture::new(root);
        // The root file alone decides, never a nested one.
        f.file("docs/.permissions", ON);
        f.file("docs/a.md", "text");
        f.link("docs/link", "a.md");
        let head = f.commit();
        let upstream = listing(f.main.path(), &head.to_hex());
        let facet = f.facet(head, &everything());
        assert_eq!(links(&facet).len(), usize::from(served), "{root:?}");
        if served {
            // Same mode, same target bytes: the very same objects.
            assert_eq!(facet, upstream);
        }
    }
    // A link in place of the rules is not a policy.
    let f = Fixture::new(OFF);
    f.file("policy", ON);
    f.link(".permissions", "policy");
    f.link("link", "policy");
    let head = f.commit();
    assert!(links(&f.facet(head, &everything())).is_empty());
}

#[test]
fn symlink_outside_the_contract_is_masked() {
    let f = Fixture::new(ON);
    f.file("a/f", "text");
    f.file(".org/users.yaml", "users");
    f.file(".gitfacet/ci.yaml", "ci");
    f.file(".github/workflows/ci.yml", "ci");
    for (path, target) in [
        ("bad/escape", "../../outside"),
        ("bad/absolute", "/etc/passwd"),
        ("bad/control", "../a/f\n"),
        ("bad/git", "../.GIT/config"),
        ("bad/org", "../.org/users.yaml"),
        ("bad/rules", "../.permissions"),
        ("bad/ci", "../.gitfacet/ci.yaml"),
        ("bad/workflow", "../.github/workflows/ci.yml"),
        ("bad/missing", "nope"),
        ("bad/folder", "../a"),
        ("bad/cycle1", "cycle2"),
        ("bad/cycle2", "cycle1"),
        ("bad/through", "folder/f"),
    ] {
        f.link(path, target);
    }
    // Eight links reach the file, nine do not.
    f.link("chain/1", "../a/f");
    for i in 2..=9 {
        f.link(&format!("chain/{i}"), &(i - 1).to_string());
    }
    // A submodule is not a file either.
    git(
        &f.work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            &"1".repeat(40),
            "module",
        ],
    );
    f.link("bad/module", "../module");
    let head = f.commit();
    let facet = f.facet(head, &everything());
    let expected: Vec<String> = (1..=8).map(|i| format!("chain/{i}")).collect();
    assert_eq!(links(&facet), expected);
    assert!(facet.contains_key("a/f"));
}

#[test]
fn symlink_needs_every_hop_in_the_facet() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.file("secret/f", "hidden");
    f.link("docs/ok", "f");
    f.link("docs/leak", "../secret/f");
    f.link("docs/hop", "../secret/hop");
    f.link("secret/hop", "../docs/f");
    f.link("only/leak", "../secret/f");
    let head = f.commit();
    assert_eq!(links(&f.facet(head, &everything())).len(), 5);
    // Whoever cannot read secret/ gets neither the link nor the name of its target.
    for readable in [
        periods(vec![rule(&["docs/", "only/"], &[])]),
        periods(vec![rule(&[""], &["secret"])]),
    ] {
        let facet = f.facet(head, &readable);
        assert_eq!(links(&facet), ["docs/ok"]);
        assert!(facet.keys().all(|p| !p.starts_with("only/")));
        let tip = f
            .project(head, &readable, ProjectionMode::Rebuild)
            .facet_tip
            .unwrap();
        let objects = git(
            f.facets.path(),
            &["rev-list", "--objects", "--no-object-names", &tip.to_hex()],
        );
        let leak = git(&f.work, &["rev-parse", "HEAD:docs/leak"]);
        assert!(!objects.contains(leak.trim()));
    }
}

#[test]
fn symlink_follows_target_moves_deletions_and_policy_flips() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.link("docs/link", "f");
    let reader = periods(vec![rule(&["docs/"], &[])]);
    let step = |expected: &[&str]| {
        let head = f.commit();
        let resumed = f.project(head, &reader, ProjectionMode::Incremental);
        let tip = resumed.facet_tip.unwrap().to_hex();
        let served = listing(f.facets.path(), &tip);
        assert_eq!(links(&served), expected);
        // A full rebuild gives the same commits.
        let full = f.project(head, &reader, ProjectionMode::Rebuild);
        assert_eq!(full.facet_tip, resumed.facet_tip);
        served
    };
    step(&["docs/link"]);
    // Target deleted: the link leaves in the same commit, then comes back with it.
    f.remove("docs/f");
    f.file("docs/other", "other");
    assert_eq!(step(&[]).len(), 1);
    f.file("docs/f", "again");
    step(&["docs/link"]);
    // Moved, with then without its link.
    std::fs::rename(f.work.join("docs/f"), f.work.join("docs/g")).unwrap();
    step(&[]);
    f.link("docs/link", "g");
    step(&["docs/link"]);
    // The reader cannot see the root rules, yet the flip applies to their facet.
    f.file(".permissions", OFF);
    step(&[]);
    f.file(".permissions", ON);
    step(&["docs/link"]);
}

#[test]
fn symlink_policy_flip_is_not_skipped_by_changed_path_filters() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.link("docs/link", "f");
    f.commit();
    f.file(".permissions", OFF);
    let head = f.commit();
    git(
        f.main.path(),
        &["commit-graph", "write", "--reachable", "--changed-paths"],
    );
    let reader = periods(vec![rule(&["docs/"], &[])]);
    assert!(links(&f.facet(head, &reader)).is_empty());
}

#[test]
fn symlink_is_masked_from_the_commit_that_narrows_its_target() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.file("shared/f", "text");
    f.link("docs/link", "../shared/f");
    let open = f.commit();
    f.file("shared/.permissions", OFF);
    let closed = f.commit();
    let mut after = rule(&["docs/"], &[]);
    after.start_main = Some(closed);
    let narrowed = periods(vec![rule(&["docs/", "shared/"], &[]), after]);
    let tip = f
        .project(closed, &narrowed, ProjectionMode::Rebuild)
        .facet_tip
        .unwrap()
        .to_hex();
    let now = listing(f.facets.path(), &tip);
    assert_eq!(now.keys().collect::<Vec<_>>(), ["docs/f"]);
    // One single commit removed both the target and the link.
    let before = listing(f.facets.path(), &format!("{tip}^"));
    assert_eq!(links(&before), ["docs/link"]);
    assert!(before.contains_key("shared/f"));
    assert_ne!(open, closed);
}

/// Replays, from the facet of `reader` at `head`, a client commit made by `edit` in a clone.
fn replayed(
    f: &Fixture,
    head: Oid,
    reader: &FacetPeriods,
    edit: impl Fn(&Path),
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let facet_tip = f
        .project(head, reader, ProjectionMode::Rebuild)
        .facet_tip
        .unwrap()
        .to_hex();
    let client = tempfile::tempdir().unwrap();
    git(client.path(), &["init", "-q"]);
    git(client.path(), &["config", "user.name", "client"]);
    git(
        client.path(),
        &["config", "user.email", "c@example.invalid"],
    );
    git(
        client.path(),
        &["fetch", "-q", f.facets.path().to_str().unwrap(), &facet_tip],
    );
    git(client.path(), &["checkout", "-q", "FETCH_HEAD"]);
    edit(client.path());
    git(client.path(), &["add", "-A"]);
    git(client.path(), &["commit", "-qm", "client"]);
    let oid = |spec: &str| Oid::from_hex(git(client.path(), &["rev-parse", spec]).trim()).unwrap();
    let staged = replay::replay_into_staging_with_alternates(
        &f.config(),
        &f.main,
        &f.facets,
        &ReplayRequest {
            key: key(reader),
            branch: "main".into(),
            target_head: head,
            commits: vec![ReplayCommitInput {
                upstream_commit: oid("HEAD"),
                tree: oid("HEAD^{tree}"),
                parents: vec![],
                message: vec![],
            }],
            periods: reader.clone(),
        },
        &[&client.path().join(".git/objects")],
    )
    .unwrap();
    (
        listing(staged.path(), &staged.upstream_commit.to_hex()),
        listing(staged.path(), &staged.projected_facet_tip.unwrap().to_hex()),
    )
}

#[test]
fn symlink_mode_and_masked_links_survive_replay() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.file("secret/f", "hidden");
    f.link("docs/ok", "f");
    f.link("docs/masked", "../secret/f");
    f.link("alone/masked", "../secret/f");
    let head = f.commit();
    let before = listing(f.main.path(), &head.to_hex());
    let reader = periods(vec![rule(&["docs/", "alone/"], &[])]);
    let (upstream, facet) = replayed(&f, head, &reader, |client| {
        assert!(!client.join("docs/masked").is_symlink());
        std::fs::write(client.join("docs/f"), "edited").unwrap();
        std::os::unix::fs::symlink("ok", client.join("docs/new")).unwrap();
    });
    for path in [
        "docs/ok",
        "docs/masked",
        "alone/masked",
        "secret/f",
        ".permissions",
    ] {
        assert_eq!(upstream[path], before[path], "{path}");
    }
    assert_ne!(upstream["docs/f"], before["docs/f"]);
    assert!(upstream["docs/new"].starts_with("120000 "));
    assert_eq!(links(&facet), ["docs/new", "docs/ok"]);
    assert_eq!(facet["docs/ok"], before["docs/ok"]);

    // Neither a file nor a folder of the client replaces a link it was not shown.
    let (upstream, _) = replayed(&f, head, &reader, |client| {
        std::fs::write(client.join("docs/masked"), "mine").unwrap();
        std::fs::write(client.join("docs/f"), "edited").unwrap();
    });
    assert_eq!(upstream["docs/masked"], before["docs/masked"]);
    let (upstream, _) = replayed(&f, head, &reader, |client| {
        std::fs::create_dir(client.join("docs/masked")).unwrap();
        std::fs::write(client.join("docs/masked/f"), "mine").unwrap();
    });
    assert_eq!(upstream["docs/masked"], before["docs/masked"]);
}

#[test]
fn symlink_reads_return_the_target_or_nothing() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.file("secret/f", "hidden");
    f.link("docs/ok", "f");
    f.link("docs/twice", "ok");
    f.link("docs/leak", "../secret/f");
    let head = f.commit();
    let reader = periods(vec![rule(&["docs/"], &[])]);
    let tip = f
        .project(head, &reader, ProjectionMode::Rebuild)
        .facet_tip
        .unwrap();
    let blob = |path: &str| read::blob(f.facets.path(), tip, path).unwrap();
    let file = blob("docs/f").unwrap();
    assert_eq!(file.bytes, b"text");
    for path in ["docs/ok", "docs/twice"] {
        assert_eq!(blob(path), Some(file.clone()), "{path}");
    }
    for path in ["docs/leak", "secret/f", "docs/nope", "docs/ok/x", "docs"] {
        assert_eq!(blob(path), None, "{path}");
    }
    let tree = read::tree(f.facets.path(), tip).unwrap();
    let files: Vec<_> = tree
        .entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| (e.path.as_str(), e.size, e.sha))
        .collect();
    assert_eq!(
        files,
        [
            ("docs/f", Some(4), Some(file.sha)),
            ("docs/ok", Some(4), Some(file.sha)),
            ("docs/twice", Some(4), Some(file.sha)),
        ]
    );
}

#[test]
fn symlink_left_raw_in_an_older_facet_is_never_followed_out_of_it() {
    // Facets materialized before this rule may still hold any link.
    let f = Fixture::new(OFF);
    f.file("docs/f", "text");
    f.link("docs/out", "../secret/f");
    f.link("docs/etc", "/etc/passwd");
    f.link("docs/up", "../../../../etc/passwd");
    let raw = f.commit();
    let repo = f.main.path();
    for path in ["docs/out", "docs/etc", "docs/up"] {
        assert_eq!(read::blob(repo, raw, path).unwrap(), None, "{path}");
    }
    let tree = read::tree(repo, raw).unwrap();
    let files: Vec<_> = tree.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(files, [".permissions", "docs", "docs/f"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn symlink_policy_flip_reaches_every_facet_in_the_fanout() {
    let f = Fixture::new(ON);
    f.file("docs/f", "text");
    f.link("docs/link", "f");
    let head = f.commit();
    let reader = periods(vec![rule(&["docs/"], &[])]);
    let engine = FacetEngine::new(EngineConfig {
        cache_root: f.dir.path().to_path_buf(),
        ..EngineConfig::default()
    });
    engine
        .project_facet(ProjectRequest {
            key: key(&reader),
            branch: "main".into(),
            target_head: head,
            periods: reader.clone(),
            checkpoint: None,
            mode: ProjectionMode::Rebuild,
        })
        .await
        .unwrap();
    f.file(".permissions", OFF);
    let flipped = f.commit();
    let outcome = engine
        .publish_push_and_fanout(FanoutRequest {
            upstream_head: flipped,
            targets: vec![FanoutTarget {
                periods: None,
                key: key(&reader),
                branch: "main".into(),
            }],
        })
        .await
        .unwrap();
    assert_eq!(outcome.updated, 1);
    let tip = gitfacet_engine::refs::ref_oid(
        f.facets.path(),
        &gitfacet_engine::refs::branch_ref(&reader.filter_hash, "main"),
    )
    .unwrap()
    .unwrap();
    assert!(links(&listing(f.facets.path(), &tip.to_hex())).is_empty());
}
