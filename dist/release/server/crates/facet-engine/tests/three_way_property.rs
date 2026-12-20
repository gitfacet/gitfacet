use gitacl_core::{Checkpoint, FacetKey, Oid, PeriodRule, ProjectRequest, ProjectionMode, Sha256};
use gitfacet_engine::{
    layout::{FacetRepository, MainRepository},
    periods_codec,
    project::classify_event,
    EngineConfig,
};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha20Rng;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// A small deterministic property harness. The full fixture generator supplies the large DAG
/// benchmark, while this test keeps the projection invariants cheap enough for every CI run.
#[test]
fn seeded_random_periods_round_trip_without_hash_or_oid_drift() {
    let mut rng = ChaCha20Rng::seed_from_u64(0x43914);
    for _ in 0..100 {
        let mut rules = vec![PeriodRule {
            rule_id: Sha256([0; 32]),
            start_main: None,
            include_dirs: vec!["public/".into()],
            include_files: Vec::new(),
            exclude_paths: Vec::new(),
            history_no_splice: false,
        }];
        if rng.gen_bool(0.5) {
            rules.push(PeriodRule {
                rule_id: Sha256([0; 32]),
                start_main: Some(Oid([rng.gen(); 20])),
                include_dirs: vec!["shared/".into()],
                include_files: Vec::new(),
                exclude_paths: if rng.gen_bool(0.5) {
                    vec!["shared/private/".into()]
                } else {
                    Vec::new()
                },
                history_no_splice: rng.gen_bool(0.5),
            });
        }
        let (bytes, hash) = periods_codec::encode(&rules);
        let decoded = periods_codec::decode_and_verify(&bytes, hash, 32, 64 * 1024).unwrap();
        let (again, again_hash) = periods_codec::encode(&decoded.rules);
        assert_eq!(bytes, again);
        assert_eq!(hash, again_hash);
        assert_eq!(
            classify_event(false, false, false, false, false),
            gitfacet_engine::EventClass::Content
        );
    }
}

struct PropertyFixture {
    _dir: TempDir,
    main: MainRepository,
    facets: FacetRepository,
    work: PathBuf,
}

impl PropertyFixture {
    fn new(seed: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo_name = format!("org/repo-{seed}");
        let main = MainRepository::new(dir.path(), "tenant", &repo_name).unwrap();
        let facets = FacetRepository::new(&main).unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-b", "main"]);
        git(&work, &["config", "user.name", "property"]);
        git(&work, &["config", "user.email", "property@example.invalid"]);
        Self {
            _dir: dir,
            main,
            facets,
            work,
        }
    }

    fn commit(&self, message: &str) -> Oid {
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "-m", message]);
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.work)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let head = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        git(
            &self.work,
            &["push", self.main.path().to_str().unwrap(), "main"],
        );
        Oid::from_hex(&head).unwrap()
    }
}

fn git(work: &Path, args: &[&str]) {
    assert!(Command::new("git")
        .arg("-C")
        .arg(work)
        .args(args)
        .status()
        .unwrap()
        .success());
}

fn fixture_periods(seed: u64) -> gitacl_core::FacetPeriods {
    let mut rng = ChaCha20Rng::seed_from_u64(seed);
    let rule = PeriodRule {
        rule_id: Sha256([0; 32]),
        start_main: None,
        include_dirs: vec!["public/".into()],
        include_files: if rng.gen_bool(0.5) {
            vec!["README".into()]
        } else {
            vec![]
        },
        exclude_paths: if rng.gen_bool(0.5) {
            vec!["public/private/".into()]
        } else {
            vec![]
        },
        history_no_splice: rng.gen_bool(0.5),
    };
    let (canonical_blob, filter_hash) = periods_codec::encode(std::slice::from_ref(&rule));
    gitacl_core::FacetPeriods {
        rules: vec![rule],
        canonical_blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash,
    }
}

fn project(
    fixture: &PropertyFixture,
    head: Oid,
    periods: gitacl_core::FacetPeriods,
    mode: ProjectionMode,
    checkpoint: Option<Checkpoint>,
) -> gitacl_core::ProjectOutcome {
    let key = FacetKey {
        repo: gitacl_core::TenantContext {
            id: "tenant".into(),
            repo: fixture.main.repo().into(),
            branch: "main".into(),
        }
        .cache_key(),
        filter_hash: periods.filter_hash,
    };
    gitfacet_engine::project::project_facet(
        &EngineConfig {
            cache_root: fixture._dir.path().join("cache"),
            ..EngineConfig::default()
        },
        &fixture.main,
        &fixture.facets,
        ProjectRequest {
            key,
            branch: "main".into(),
            target_head: head,
            periods,
            checkpoint,
            mode,
        },
    )
    .unwrap()
}

#[test]
fn seeded_merge_dags_match_incremental_and_rebuild_projection() {
    if std::env::var("JOSH_ORACLE").ok().as_deref() == Some("1") {
        let hook = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join("tests/oracle/josh/self-test.sh");
        assert!(
            hook.is_file(),
            "Josh oracle hook is missing: {}",
            hook.display()
        );
        assert!(Command::new(hook).status().unwrap().success());
    }
    for seed in 0..20u64 {
        let fixture = PropertyFixture::new(seed);
        std::fs::create_dir_all(fixture.work.join("public/private")).unwrap();
        std::fs::write(fixture.work.join("public/file"), format!("public-{seed}")).unwrap();
        std::fs::write(fixture.work.join("public/private/hidden"), b"hidden").unwrap();
        let root = fixture.commit("root");
        if seed % 4 == 0 {
            std::fs::rename(
                fixture.work.join("public/file"),
                fixture.work.join("public/renamed"),
            )
            .unwrap();
        } else if seed % 5 == 0 {
            std::fs::remove_file(fixture.work.join("public/file")).unwrap();
        }
        std::fs::write(fixture.work.join("hidden-only"), b"secret").unwrap();
        let boundary = fixture.commit("hidden-only");
        git(&fixture.work, &["checkout", "-b", "side", &root.to_hex()]);
        std::fs::write(fixture.work.join("public/side"), format!("side-{seed}")).unwrap();
        let side = fixture.commit("side");
        git(&fixture.work, &["checkout", "main"]);
        git(
            &fixture.work,
            &["merge", "--no-ff", "-m", "merge", &side.to_hex()],
        );
        let out = Command::new("git")
            .arg("-C")
            .arg(&fixture.work)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let head = Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
        git(
            &fixture.work,
            &["push", fixture.main.path().to_str().unwrap(), "main"],
        );
        let periods = fixture_periods(seed);
        let first = project(
            &fixture,
            boundary,
            periods.clone(),
            ProjectionMode::Rebuild,
            None,
        );
        let periods_oid = gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::periods_ref(&periods.filter_hash),
        )
        .unwrap()
        .unwrap();
        let checkpoint = Checkpoint {
            last_upstream: boundary,
            facet_tip: first.facet_tip,
            periods_blob_oid: periods_oid,
            periods_hash: periods.filter_hash,
        };
        let incremental = project(
            &fixture,
            head,
            periods.clone(),
            ProjectionMode::Incremental,
            Some(checkpoint),
        );
        let incremental_m2f_root = gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::m2f_ref(&periods.filter_hash),
        )
        .unwrap()
        .unwrap();
        let incremental_f2m_root = gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::f2m_ref(&periods.filter_hash),
        )
        .unwrap()
        .unwrap();
        let incremental_m2f =
            gitfacet_engine::mapping::enumerate(fixture.facets.path(), incremental_m2f_root)
                .unwrap();
        let incremental_f2m =
            gitfacet_engine::mapping::enumerate(fixture.facets.path(), incremental_f2m_root)
                .unwrap();
        let periods_hash = periods.filter_hash;
        let rebuilt = project(&fixture, head, periods, ProjectionMode::Rebuild, None);
        assert_eq!(incremental.facet_tip, rebuilt.facet_tip, "seed {seed}");
        let rebuilt_m2f_root = gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::m2f_ref(&periods_hash),
        )
        .unwrap()
        .unwrap();
        let rebuilt_f2m_root = gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::f2m_ref(&periods_hash),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            incremental_m2f,
            gitfacet_engine::mapping::enumerate(fixture.facets.path(), rebuilt_m2f_root).unwrap(),
            "seed {seed} m2f"
        );
        assert_eq!(
            incremental_f2m,
            gitfacet_engine::mapping::enumerate(fixture.facets.path(), rebuilt_f2m_root).unwrap(),
            "seed {seed} f2m"
        );
        assert_eq!(
            incremental_m2f_root, rebuilt_m2f_root,
            "seed {seed} m2f root"
        );
        assert_eq!(
            incremental_f2m_root, rebuilt_f2m_root,
            "seed {seed} f2m root"
        );
        let output = Command::new("git")
            .args([
                "--git-dir",
                fixture.facets.path().to_str().unwrap(),
                "rev-list",
                "--objects",
                "--glob=refs/namespaces/facets/refs/namespaces/*/refs/heads/*",
            ])
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&output.stdout).contains("hidden-only"));
        let advertised = Command::new("git")
            .env("GIT_NAMESPACE", format!("facets/{periods_hash}"))
            .args([
                "upload-pack",
                "--stateless-rpc",
                "--advertise-refs",
                fixture.facets.path().to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&advertised.stdout).contains("refs/facets-meta"));
    }
}

#[test]
fn seeded_merge_oracle_preserves_parent_order_across_cold_incremental_and_restart() {
    let fixture = PropertyFixture::new(0x5eed);
    std::fs::create_dir_all(fixture.work.join("public")).unwrap();
    std::fs::write(fixture.work.join("public/root"), "root").unwrap();
    let root = fixture.commit("root");
    git(&fixture.work, &["checkout", "-b", "side"]);
    std::fs::write(fixture.work.join("public/side"), "side").unwrap();
    let side = fixture.commit("side");
    git(&fixture.work, &["checkout", "main"]);
    std::fs::write(fixture.work.join("public/main"), "main").unwrap();
    fixture.commit("main");
    git(
        &fixture.work,
        &["merge", "--no-ff", "-m", "merge", &side.to_hex()],
    );
    let head = Oid::from_hex(
        String::from_utf8_lossy(
            &Command::new("git")
                .arg("-C")
                .arg(&fixture.work)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .trim(),
    )
    .unwrap();
    git(
        &fixture.work,
        &["push", fixture.main.path().to_str().unwrap(), "main"],
    );
    let periods = fixture_periods(0x5eed);
    let cold = project(
        &fixture,
        root,
        periods.clone(),
        ProjectionMode::Rebuild,
        None,
    );
    let periods_oid = gitfacet_engine::refs::ref_oid(
        fixture.facets.path(),
        &gitfacet_engine::refs::periods_ref(&periods.filter_hash),
    )
    .unwrap()
    .unwrap();
    let checkpoint = Checkpoint {
        last_upstream: root,
        facet_tip: cold.facet_tip,
        periods_blob_oid: periods_oid,
        periods_hash: periods.filter_hash,
    };
    let incremental = project(
        &fixture,
        head,
        periods.clone(),
        ProjectionMode::Incremental,
        Some(checkpoint.clone()),
    );
    let restarted = project(&fixture, head, periods, ProjectionMode::Rebuild, None);
    assert_eq!(incremental.facet_tip, restarted.facet_tip);
    assert_ne!(incremental.facet_tip, None);

    let main_repo = gix::open(fixture.main.path()).unwrap();
    let commit = main_repo
        .find_commit(gix::ObjectId::from_bytes_or_panic(head.as_bytes()))
        .unwrap();
    let raw_parents: Vec<Oid> = commit
        .parent_ids()
        .map(|parent| Oid::from_hex(&parent.to_hex().to_string()).unwrap())
        .collect();
    assert_eq!(raw_parents.len(), 2);
    assert_eq!(raw_parents[1], side);

    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![head];
    while let Some(current) = pending.pop() {
        if !seen.insert(current) {
            continue;
        }
        let current_commit = main_repo
            .find_commit(gix::ObjectId::from_bytes_or_panic(current.as_bytes()))
            .unwrap();
        pending.extend(
            current_commit
                .parent_ids()
                .map(|parent| Oid::from_hex(&parent.to_hex().to_string()).unwrap()),
        );
    }
    assert!(seen.contains(&root));
    assert!(seen.contains(&side));
}

#[test]
fn git_bloom_and_odb_rebuilds_agree_on_seeded_policy_dags() {
    for seed in 0..6 {
        let fixture = PropertyFixture::new(seed);
        let mut rng = ChaCha20Rng::seed_from_u64(seed);
        let work = &fixture.work;
        for dir in ["public/sub", "closed", "extra"] {
            std::fs::create_dir_all(work.join(dir)).unwrap();
        }
        for file in ["public/sub/file", "closed/hidden", "extra/override"] {
            std::fs::write(work.join(file), file).unwrap();
        }
        let root = fixture.commit("root");
        let mut bounds = Vec::new();
        for n in 0..12 {
            let file = match n {
                3 | 9 => ".permissions",
                6 => {
                    git(work, &["mv", "public/sub/file", "closed/moved"]);
                    "closed/moved"
                }
                _ => ["public/sub/edit", "extra/override", "closed/hidden"][rng.gen_range(0..3)],
            };
            std::fs::write(work.join(file), format!("{seed}/{n}")).unwrap();
            let id = fixture.commit("change");
            if n == 3 || n == 9 {
                bounds.push(id);
            }
        }
        git(work, &["checkout", "-b", "side", &root.to_hex()]);
        std::fs::write(work.join("public/sub/side"), "side").unwrap();
        let side = fixture.commit("side");
        git(work, &["checkout", "main"]);
        git(work, &["merge", "--no-ff", "-m", "merge", &side.to_hex()]);
        git(work, &["commit", "--allow-empty", "-m", "empty"]);
        for n in 0..515 {
            std::fs::write(work.join(format!("closed/{n}")), "overflow").unwrap();
        }
        std::fs::write(work.join("extra/override"), "last").unwrap();
        let tip = fixture.commit("overflow");
        let mut root_rule = fixture_periods(seed).rules.remove(0);
        root_rule.include_files = vec!["extra/override".into()];
        let mut grant = root_rule.clone();
        grant.start_main = Some(bounds[0]);
        grant.include_dirs.push("closed/".into());
        let mut revoke = root_rule.clone();
        revoke.start_main = Some(bounds[1]);
        revoke.include_dirs.clear();
        let (bytes, hash) = periods_codec::encode(&[root_rule, grant, revoke]);
        let periods = periods_codec::decode_and_verify(&bytes, hash, 10, 65536).unwrap();
        let plain = project(
            &fixture,
            tip,
            periods.clone(),
            ProjectionMode::Rebuild,
            None,
        );
        git(
            fixture.main.path(),
            &[
                "commit-graph",
                "write",
                "--reachable",
                "--changed-paths",
                "--split",
            ],
        );
        let accelerated = project(&fixture, tip, periods, ProjectionMode::Rebuild, None);
        assert_eq!(plain.facet_tip, accelerated.facet_tip, "seed {seed}");
        assert_eq!(plain.f2m, accelerated.f2m, "seed {seed}");
        assert_eq!(plain.m2f, accelerated.m2f, "seed {seed}");
    }
}

#[test]
fn deep_merge_beyond_ancestry_max_commits_simplifies_cleanly() {
    let fixture = PropertyFixture::new(909);
    std::fs::create_dir_all(fixture.work.join("public")).unwrap();
    // Build >110 commits on main (beyond default ancestry_max_commits = 100), then merge a side branch.
    for i in 0..115 {
        std::fs::write(fixture.work.join("public/main.txt"), format!("main-{i}\n")).unwrap();
        git(&fixture.work, &["add", "-A"]);
        git(&fixture.work, &["commit", "-q", "-m", &format!("main-{i}")]);
    }
    git(&fixture.work, &["checkout", "-q", "-b", "side"]);
    std::fs::write(fixture.work.join("public/side.txt"), "side-1\n").unwrap();
    git(&fixture.work, &["add", "-A"]);
    git(&fixture.work, &["commit", "-q", "-m", "side-1"]);
    git(&fixture.work, &["checkout", "-q", "main"]);
    // Advance main 3 commits past the fork so main's parent depth (118) strictly exceeds
    // side's parent depth (116), exercising the BFS depth-pruning path rather than the shortcut.
    for j in 0..3 {
        std::fs::write(fixture.work.join("public/main.txt"), format!("after-{j}\n")).unwrap();
        git(&fixture.work, &["add", "-A"]);
        git(
            &fixture.work,
            &["commit", "-q", "-m", &format!("main-after-fork-{j}")],
        );
    }
    git(
        &fixture.work,
        &["merge", "-q", "--no-ff", "side", "-m", "merge deep side"],
    );
    git(
        &fixture.work,
        &["push", "-q", fixture.main.path().to_str().unwrap(), "main"],
    );
    let out = Command::new("git")
        .arg("-C")
        .arg(&fixture.work)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let tip = Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim()).unwrap();

    let rule = PeriodRule {
        rule_id: Sha256([0; 32]),
        start_main: None,
        include_dirs: vec!["public/".into()],
        include_files: Vec::new(),
        exclude_paths: Vec::new(),
        history_no_splice: false,
    };
    let (bytes, hash) = periods_codec::encode(&[rule]);
    let periods = periods_codec::decode_and_verify(&bytes, hash, 10, 65536).unwrap();
    // Even with a tiny 20-visit simplify budget on a 120-commit deep history, topological depth
    // pruning stops BFS at depth(ancestor) instead of walking the entire pre-fork history.
    let tight_config = EngineConfig {
        cache_root: fixture._dir.path().join("cache"),
        max_simplify_edge_visits: 20,
        ..EngineConfig::default()
    };
    let key = FacetKey {
        repo: gitacl_core::TenantContext {
            id: "tenant".into(),
            repo: fixture.main.repo().into(),
            branch: "main".into(),
        }
        .cache_key(),
        filter_hash: periods.filter_hash,
    };
    let outcome = gitfacet_engine::project::project_facet(
        &tight_config,
        &fixture.main,
        &fixture.facets,
        ProjectRequest {
            key,
            branch: "main".into(),
            target_head: tip,
            periods,
            checkpoint: None,
            mode: ProjectionMode::Rebuild,
        },
    )
    .unwrap();
    let facet_tip = outcome.facet_tip.expect("deep merge must emit facet tip");
    let parents_out = Command::new("git")
        .arg("-C")
        .arg(fixture.facets.path())
        .args(["rev-list", "--parents", "-1", &facet_tip.to_hex()])
        .output()
        .unwrap();
    assert!(parents_out.status.success());
    let parents_text = String::from_utf8_lossy(&parents_out.stdout);
    let fields: Vec<&str> = parents_text.split_whitespace().collect();
    assert_eq!(
        fields.len(),
        3,
        "deep merge facet commit must keep both parents: {fields:?}"
    );
}
