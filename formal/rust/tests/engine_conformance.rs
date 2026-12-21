//! Exercise the Lean vectors through real bare object databases and protected refs.
use acl::{Acl, Move, NativePeriodRule, NativeView, PeriodError, RightsHistory, RightsState};
use gitacl_core::TenantContext;
use gitfacet_engine::{
    commit,
    layout::{FacetRepository, MainRepository},
    mapping, periods_codec,
    project::project_facet,
    read, refs,
    replay::replay_into_staging,
    EngineConfig, FacetKey, FacetPeriods, Oid, ProjectOutcome, ProjectRequest, ProjectionMode,
    ReplayCommitInput, ReplayRequest,
};
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{collections::BTreeMap, path::Path, process::Command, sync::Arc};
use tracing::{field, span, Event, Metadata, Subscriber};

type Files = BTreeMap<String, String>;

#[derive(Deserialize)]
struct Vectors<T> {
    schema_version: u32,
    scenarios: Vec<T>,
}

fn scenarios<T: serde::de::DeserializeOwned>(json: &str, count: usize) -> Vec<T> {
    let v: Vectors<T> = serde_json::from_str(json).unwrap();
    assert_eq!(v.schema_version, 1);
    assert_eq!(v.scenarios.len(), count);
    v.scenarios
}

fn parse(files: &Files) -> Acl {
    Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap()
}

fn periods(view: &NativeView) -> FacetPeriods {
    periods_codec::from_native_view_checked(view, |s| Oid::from_hex(s).ok()).unwrap()
}

fn single(rule: NativePeriodRule) -> FacetPeriods {
    periods(&NativeView {
        periods: vec![rule],
        bounds: vec![],
    })
}

fn key(p: &FacetPeriods) -> FacetKey {
    FacetKey {
        repo: TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        }
        .cache_key(),
        filter_hash: p.filter_hash,
    }
}

struct Repos {
    main: MainRepository,
    facets: FacetRepository,
    root: tempfile::TempDir,
}

impl Repos {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let main = MainRepository::new(root.path(), "tenant", "org/repo").unwrap();
        let facets = FacetRepository::new(&main).unwrap();
        Self { main, facets, root }
    }

    fn config(&self) -> EngineConfig {
        EngineConfig {
            cache_root: self.root.path().to_owned(),
            ..Default::default()
        }
    }

    // Fixed signatures make the four independently constructed DAGs byte-identical.
    fn commit(&self, files: &Files, parents: &[Oid], message: &str) -> Oid {
        Self::write_commit(&self.main.open().unwrap(), files, parents, message)
    }

    fn write_commit(repo: &gix::Repository, files: &Files, parents: &[Oid], message: &str) -> Oid {
        let mut tree = repo.empty_tree().edit().unwrap();
        for (path, data) in files {
            let id = repo.write_blob(data.as_bytes()).unwrap();
            tree.upsert(path.as_str(), gix::objs::tree::EntryKind::Blob, id)
                .unwrap();
        }
        let author = gix::actor::Signature {
            name: "Test".into(),
            email: "test@example.invalid".into(),
            time: Default::default(),
        };
        let id = repo
            .write_object(gix::objs::Commit {
                tree: tree.write().unwrap().detach(),
                parents: parents
                    .iter()
                    .map(|p| gix::ObjectId::from_bytes_or_panic(p.as_bytes()))
                    .collect(),
                author: author.clone(),
                committer: author,
                encoding: None,
                message: message.into(),
                extra_headers: Vec::new(),
            })
            .unwrap();
        Oid::from_hex(&id.to_string()).unwrap()
    }

    fn project(&self, head: Oid, p: &FacetPeriods, mode: ProjectionMode) -> ProjectOutcome {
        project_facet(
            &self.config(),
            &self.main,
            &self.facets,
            ProjectRequest {
                key: key(p),
                branch: "main".into(),
                target_head: head,
                periods: p.clone(),
                checkpoint: None,
                mode,
            },
        )
        .unwrap()
    }

    fn reference(&self, name: String) -> Oid {
        refs::ref_oid(self.facets.path(), &name).unwrap().unwrap()
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.main.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn contents(repo: &Path, tip: Oid) -> Files {
    let mut files = Files::new();
    let entries = read::tree(repo, tip).unwrap().entries;
    for entry in entries.iter().filter(|e| !e.is_dir) {
        let blob = read::blob(repo, tip, &entry.path).unwrap().unwrap();
        assert_eq!(entry.sha, Some(blob.sha));
        assert_eq!(entry.size, Some(blob.bytes.len() as u64));
        assert!(files
            .insert(entry.path.clone(), String::from_utf8(blob.bytes).unwrap())
            .is_none());
    }
    for dir in entries.iter().filter(|e| e.is_dir) {
        assert!(
            files
                .keys()
                .any(|p| p.starts_with(&format!("{}/", dir.path))),
            "unexpected empty directory {}",
            dir.path
        );
    }
    files
}

#[derive(Deserialize)]
struct Projection {
    id: String,
    user: String,
    files: Files,
    upstream_tree: Files,
    upstream_tree_alt: Files,
    expected_filtered: Files,
}

#[test]
fn projection_noninterference_10_vectors() {
    for s in scenarios::<Projection>(
        include_str!("../../vectors/projection_conformance.json"),
        10,
    ) {
        let p = single(parse(&s.files).compile_native(&s.user).unwrap().unwrap());
        let mut tips = Vec::new();
        for tree in [&s.upstream_tree, &s.upstream_tree_alt] {
            let db = Repos::new();
            let head = db.commit(tree, &[], &s.id);
            let result = db.project(head, &p, ProjectionMode::Rebuild);
            let tip = result.facet_tip.unwrap();
            assert_eq!(
                contents(db.facets.path(), tip),
                s.expected_filtered,
                "{}",
                s.id
            );
            for path in tree
                .keys()
                .filter(|k| !s.expected_filtered.contains_key(*k))
            {
                assert!(
                    read::blob(db.facets.path(), tip, path).unwrap().is_none(),
                    "{}: {path}",
                    s.id
                );
            }
            tips.push(tip);
        }
        assert_eq!(tips[0], tips[1], "{}", s.id);
    }
}

#[derive(Deserialize)]
struct Period {
    id: String,
    user: String,
    path: String,
    states: Vec<State>,
    moves: Vec<Rename>,
    expected_period_start: Option<usize>,
    expected_visible_at: Vec<Probe>,
}

#[derive(Deserialize)]
struct State {
    commit: String,
    files: Option<Files>,
}

#[derive(Deserialize)]
struct Rename {
    state: usize,
    rank: usize,
    src: String,
    dst: String,
}

#[derive(Deserialize)]
struct Probe {
    state: usize,
    rank: usize,
    visible: bool,
}

type Position = (usize, usize);

fn projected_visibility(
    db: &Repos,
    s: &Period,
    positions: &BTreeMap<Position, (Oid, Files)>,
    view: Option<NativeView>,
) -> BTreeMap<Position, bool> {
    // A completely revoked view normally has no namespace. Also exercise
    // the engine's deny-all initial rule and verify absence on disk.
    let p = view.as_ref().map(periods).unwrap_or_else(|| {
        single(NativePeriodRule {
            start_main: None,
            include_dirs: vec![],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: false,
        })
    });
    let head = positions.last_key_value().unwrap().1 .0;
    let result = db.project(head, &p, ProjectionMode::Rebuild);
    let root = db.reference(refs::m2f_ref(&p.filter_hash));
    assert_eq!(
        mapping::lookup_m2f(db.facets.path(), root, head).unwrap(),
        result.facet_tip
    );
    let read_path = |tip: Option<Oid>| {
        tip.and_then(|id| read::blob(db.facets.path(), id, &s.path).unwrap())
            .map(|b| b.bytes)
    };
    let mut visibility = BTreeMap::new();
    for (&pos, (oid, tree)) in positions {
        let projected = mapping::lookup_m2f(db.facets.path(), root, *oid).unwrap();
        let mut bytes = read_path(projected);
        let expected = if let Some(text) = tree.get(&s.path) {
            text.as_bytes()
        } else {
            // A rename can leave the probed path absent even when readable.
            // Test that permission on a separate child without changing the move.
            assert!(bytes.is_none(), "{} stale blob at {pos:?}", s.id);
            let mut witness = tree.clone();
            witness.insert(s.path.clone(), "probe".into());
            let child = db.commit(&witness, &[*oid], "path probe");
            bytes = read_path(db.project(child, &p, ProjectionMode::Rebuild).facet_tip);
            b"probe"
        };
        if let Some(actual) = &bytes {
            assert_eq!(actual, expected, "{} at {pos:?}", s.id);
        }
        visibility.insert(pos, bytes.is_some());
    }
    visibility
}

#[test]
fn historical_periods_and_revocation_12_vectors() {
    for s in scenarios::<Period>(include_str!("../../vectors/periods_conformance.json"), 12) {
        let db = Repos::new();
        let mut history = RightsHistory {
            from_root: true,
            states: vec![],
            moves: vec![],
        };
        let mut positions = BTreeMap::new();
        let mut renames = Vec::new();
        let mut data = Files::new();
        let mut parent = None;
        for m in &s.moves {
            data.entry(m.src.clone())
                .or_insert_with(|| format!("original {}", m.src));
        }
        for (i, state) in s.states.iter().enumerate() {
            let policy = state
                .files
                .clone()
                .unwrap_or_else(|| Files::from([(".permissions".into(), "invalid: [".into())]));
            let last_rank = s
                .moves
                .iter()
                .filter(|m| m.state == i)
                .map(|m| m.rank)
                .max()
                .unwrap_or(0);
            for rank in 0..=last_rank {
                let moves = || s.moves.iter().filter(|m| (m.state, m.rank) == (i, rank));
                for m in moves() {
                    let bytes = data.remove(&m.src).unwrap();
                    data.insert(m.dst.clone(), bytes);
                }
                if !s.moves.iter().any(|m| m.src == s.path || m.dst == s.path) {
                    data.insert(s.path.clone(), format!("{}-{i}-{rank}", s.id));
                }
                let mut tree = policy.clone();
                tree.extend(data.clone());
                let oid = db.commit(
                    &tree,
                    parent.as_slice(),
                    &format!("{}-{rank}", state.commit),
                );
                positions.insert((i, rank), (oid, tree));
                parent = Some(oid);
                if rank == 0 {
                    history.states.push(RightsState {
                        commit: oid.to_hex(),
                        acl: state.files.as_ref().map(|f| Arc::new(parse(f))),
                    });
                }
                for m in moves() {
                    renames.push(Move {
                        state: i,
                        commit: oid.to_hex(),
                        from: m.src.clone(),
                        to: m.dst.clone(),
                    });
                }
            }
        }
        assert!(!s.expected_visible_at.is_empty());
        let view = history.view_native(&s.user);
        if s.states.last().unwrap().files.is_none() {
            assert_eq!(view, Err(PeriodError::InvalidHead), "{}", s.id);
            assert!(
                s.expected_period_start.is_none()
                    && s.expected_visible_at.iter().all(|p| !p.visible)
            );
            continue;
        }
        // The ACL floor precedes any rename mask. Resolve each synthetic vector
        // identifier to the actual commit that carries this policy state.
        let view = view.unwrap();
        let floor = view.as_ref().and_then(|v| {
            v.periods.iter().find(|r| r.matches_path(&s.path)).map(|r| {
                r.start_main.as_ref().map_or(0, |id| {
                    history
                        .states
                        .iter()
                        .position(|st| &st.commit == id)
                        .unwrap()
                })
            })
        });
        assert_eq!(floor, s.expected_period_start, "{}", s.id);
        let mut visible = projected_visibility(&db, &s, &positions, view);
        for (&(state, rank), &allowed) in &visible {
            assert_eq!(
                allowed,
                s.expected_period_start.is_some_and(|start| state >= start),
                "{} before rename masks at ({state}, {rank})",
                s.id
            );
        }
        if !renames.is_empty() {
            history.moves = renames;
            visible =
                projected_visibility(&db, &s, &positions, history.view_native(&s.user).unwrap());
        }
        for probe in &s.expected_visible_at {
            let pos = (probe.state, probe.rank);
            assert_eq!(visible[&pos], probe.visible, "{} at {pos:?}", s.id);
        }
    }
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    tip: Oid,
    f2m: Oid,
    m2f: Oid,
    commits: Vec<(Oid, Oid, Oid, Vec<Oid>, Files)>,
}

fn identities() -> (String, String) {
    (".org/identities.yaml".into(), "version: 3\nidentities:\n  bob:\n    type: user\n    iss: https://idp.example.test\n    sub: user_bob\n".into())
}

// Read the projection counter on this test thread. This distinguishes a
// genuine Bloom miss from a graph silently ignored by the optional loader.
#[derive(Clone, Default)]
struct BloomSkips(Arc<AtomicU64>);

impl field::Visit for BloomSkips {
    fn record_u64(&mut self, field: &field::Field, value: u64) {
        if field.name() == "skipped" {
            self.0.fetch_add(value, Ordering::Relaxed);
        }
    }

    fn record_debug(&mut self, _: &field::Field, _: &dyn std::fmt::Debug) {}
}

impl Subscriber for BloomSkips {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && metadata.fields().field("skipped").is_some()
    }

    fn event(&self, event: &Event<'_>) {
        event.record(&mut self.clone());
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        unreachable!()
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

fn dag(incremental: bool, bloom: bool) -> Snapshot {
    let db = Repos::new();
    let grant = "version: 2\ninherit: false\ngrants:\n  bob: write\n";
    let deny = "version: 2\ninherit: false\ngrants: {}\n";
    let policy = |extra: &str| {
        Files::from([
            identities(),
            ("docs/.permissions".into(), grant.into()),
            ("extra/.permissions".into(), extra.into()),
        ])
    };
    let mut files = policy(grant);
    files.insert("docs/base".into(), "base".into());
    files.insert("extra/file".into(), "old".into());
    let root = db.commit(&files, &[], "root");
    files.extend(policy(deny));
    let revoked = db.commit(&files, &[root], "revoke");
    files.insert("hidden/secret".into(), "first".into());
    let checkpoint = db.commit(&files, &[revoked], "hidden only");
    let mut side = files.clone();
    side.insert("docs/side".into(), "side".into());
    let right = db.commit(&side, &[checkpoint], "side");
    files.extend(policy(grant));
    files.insert("extra/file".into(), "new".into());
    let left = db.commit(&files, &[checkpoint], "regrant");
    files.insert("docs/side".into(), "side".into());
    let merge = db.commit(&files, &[left, right], "merge");
    files.insert("hidden/secret".into(), "second".into());
    let head = db.commit(&files, &[merge], "another hidden change");
    db.git(&["update-ref", "refs/heads/main", &head.to_hex()]);
    let graph = db.main.path().join("objects/info/commit-graph");
    assert!(!graph.exists());
    if bloom {
        db.git(&["commit-graph", "write", "--reachable", "--changed-paths"]);
        db.git(&["commit-graph", "verify"]);
        let bytes = std::fs::read(graph).unwrap();
        for chunk in [b"BDAT", b"BIDX"] {
            assert!(bytes.windows(4).any(|w| w == chunk));
        }
    }
    let history = RightsHistory {
        from_root: true,
        states: [(root, grant), (revoked, deny), (left, grant)]
            .into_iter()
            .map(|(oid, acl)| RightsState {
                commit: oid.to_hex(),
                acl: Some(Arc::new(parse(&policy(acl)))),
            })
            .collect(),
        moves: vec![],
    };
    let p = periods(&history.view_native("bob").unwrap().unwrap());
    assert_eq!(p.rules.len(), 2);
    assert_eq!(p.rules[1].start_main, Some(left));
    let skips = BloomSkips::default();
    let _subscriber = tracing::subscriber::set_default(skips.clone());
    let mode = if incremental {
        let initial = db.project(checkpoint, &p, ProjectionMode::Rebuild);
        assert!(initial.rebuilt && initial.facet_tip.is_some());
        let merged = db.project(merge, &p, ProjectionMode::Incremental);
        assert!(!merged.rebuilt);
        // Resume again across a nonzero active-rule boundary.
        ProjectionMode::Incremental
    } else {
        ProjectionMode::Rebuild
    };
    let result = db.project(head, &p, mode);
    assert_eq!(result.rebuilt, !incremental);
    assert_eq!(skips.0.load(Ordering::Relaxed) > 0, bloom);
    let tip = result.facet_tip.unwrap();
    let m2f = db.reference(refs::m2f_ref(&p.filter_hash));
    let f2m = db.reference(refs::f2m_ref(&p.filter_hash));
    let repo = db.facets.open().unwrap();
    let mapped = |oid| {
        mapping::lookup_m2f(db.facets.path(), m2f, oid)
            .unwrap()
            .unwrap()
    };
    assert_eq!(mapped(root), mapped(checkpoint));
    assert_eq!(mapped(merge), tip);
    assert_eq!(
        commit::commit_parents(&repo, tip).unwrap(),
        [mapped(left), mapped(right)]
    );
    let commits = mapping::enumerate(db.facets.path(), m2f)
        .unwrap()
        .into_iter()
        .map(|(upstream, facet)| {
            let tree = commit::commit_tree(&repo, facet).unwrap();
            let parents = commit::commit_parents(&repo, facet).unwrap();
            let blobs = contents(db.facets.path(), facet);
            assert!(!blobs.contains_key("hidden/secret"));
            assert_eq!(
                blobs.get("extra/file").map(String::as_str),
                [left, merge, head].contains(&upstream).then_some("new")
            );
            (upstream, facet, tree, parents, blobs)
        })
        .collect::<Vec<_>>();
    assert_eq!(commits.len(), 7);
    assert_eq!(mapping::enumerate(db.facets.path(), f2m).unwrap().len(), 4);
    Snapshot {
        tip,
        f2m,
        m2f,
        commits,
    }
}

#[test]
fn incremental_and_rebuild_agree_with_and_without_bloom() {
    let reference = dag(false, false);
    for (incremental, bloom) in [(true, false), (false, true), (true, true)] {
        assert_eq!(
            dag(incremental, bloom),
            reference,
            "incremental={incremental} bloom={bloom}"
        );
    }
}

#[test]
fn staging_replay_preserves_hidden_subtrees() {
    let db = Repos::new();
    let policy = Files::from([
        identities(),
        (
            "docs/.permissions".into(),
            "version: 2\ninherit: false\ngrants:\n  bob: write\n".into(),
        ),
        (
            "docs/private/.permissions".into(),
            "version: 2\ninherit: false\ngrants: {}\n".into(),
        ),
    ]);
    let acl = parse(&policy);
    let p = single(acl.compile_native("bob").unwrap().unwrap());
    let hidden = Files::from([
        ("docs/private/key".into(), "preserved\0bytes".into()),
        ("docs/private/nested/record".into(), "inner".into()),
        ("unrelated/deep/data".into(), "other".into()),
    ]);
    let mut target = hidden.clone();
    target.insert("docs/file".into(), "before".into());
    target.insert("docs/deleted".into(), "delete this".into());
    let head = db.commit(&target, &[], "target");
    let parent = db
        .project(head, &p, ProjectionMode::Rebuild)
        .facet_tip
        .unwrap();
    let edits = Files::from([
        ("docs/file".into(), "after".into()),
        ("docs/new".into(), "created".into()),
    ]);
    for path in edits.keys().map(String::as_str).chain(["docs/deleted"]) {
        assert_eq!(acl.file_role("bob", path), Some(acl::Role::Write));
    }
    assert!(hidden
        .keys()
        .all(|path| acl.file_role("bob", path).is_none()));
    let pushed = Repos::write_commit(
        &db.facets.open().unwrap(),
        &edits,
        &[parent],
        "visible edits",
    );
    let request = ReplayRequest {
        key: key(&p),
        branch: "main".into(),
        target_head: head,
        commits: vec![ReplayCommitInput {
            upstream_commit: pushed,
            tree: commit::commit_tree(&db.facets.open().unwrap(), pushed).unwrap(),
            parents: vec![parent],
            message: b"visible edits".to_vec(),
        }],
        periods: p,
    };
    let staging = replay_into_staging(&db.config(), &db.main, &db.facets, &request).unwrap();
    let mut expected = hidden;
    expected.extend(edits.clone());
    assert_eq!(contents(staging.path(), staging.upstream_commit), expected);
    assert_eq!(
        contents(staging.path(), staging.projected_facet_tip.unwrap()),
        edits
    );
    assert_eq!(
        commit::commit_parents(staging.repository(), staging.upstream_commit).unwrap(),
        [head]
    );
    let path = staging.path().to_owned();
    drop(staging);
    assert!(!path.exists());
    assert_eq!(
        db.reference(refs::branch_ref(&request.key.filter_hash, "main")),
        parent
    );
}

#[test]
fn identical_rewritten_commits_keep_the_smallest_source_oid() {
    let db = Repos::new();
    let policy = Files::from([
        identities(),
        (
            "docs/.permissions".into(),
            "version: 2\ninherit: false\ngrants:\n  bob: read\n".into(),
        ),
    ]);
    let p = single(parse(&policy).compile_native("bob").unwrap().unwrap());
    let mut files = Files::from([("docs/file".into(), "old".into())]);
    let root = db.commit(&files, &[], "root");
    files.insert("docs/file".into(), "new".into());
    files.insert("secret".into(), "left".into());
    let left = db.commit(&files, &[root], "same metadata");
    files.insert("secret".into(), "right".into());
    let right = db.commit(&files, &[root], "same metadata");
    assert_ne!(left, right);
    let merge = db.commit(&files, &[left, right], "merge");
    let tip = db
        .project(merge, &p, ProjectionMode::Rebuild)
        .facet_tip
        .unwrap();
    let m2f = db.reference(refs::m2f_ref(&p.filter_hash));
    let f2m = db.reference(refs::f2m_ref(&p.filter_hash));
    for upstream in [left, right, merge] {
        assert_eq!(
            mapping::lookup_m2f(db.facets.path(), m2f, upstream).unwrap(),
            Some(tip)
        );
    }
    assert_eq!(
        mapping::lookup_f2m(db.facets.path(), f2m, tip).unwrap(),
        Some(left.min(right))
    );
    for (first, next) in [(left, right), (right, left)] {
        let saved =
            mapping::stage_mapping_updates(db.facets.path(), None, &[(tip, first)]).unwrap();
        let combined =
            mapping::stage_mapping_updates(db.facets.path(), Some(saved), &[(tip, next)]).unwrap();
        assert_eq!(
            mapping::enumerate(db.facets.path(), combined).unwrap(),
            [(tip, left.min(right))]
        );
    }
}

#[test]
fn excluding_underscore_keeps_readable_siblings() {
    let db = Repos::new();
    let policy = Files::from([
        identities(),
        (".permissions".into(), "version: 2\ninherit: true\ngrants:\n  bob: read\n".into()),
        ("docs/.permissions".into(), "version: 2\ninherit: true\ngrants: {}\nfiles:\n  _:\n    inherit: false\n    grants: {}\n".into()),
    ]);
    let rule = parse(&policy).compile_native("bob").unwrap().unwrap();
    assert!(rule.matches_path("docs/item"));
    assert!(!rule.matches_path("docs/_"));
    let expected = Files::from([
        ("docs/item".into(), "readable".into()),
        ("root".into(), "anchor".into()),
    ]);
    let mut upstream = expected.clone();
    upstream.insert("docs/_".into(), "excluded".into());
    let head = db.commit(&upstream, &[], "exclude one leaf");
    let tip = db
        .project(head, &single(rule), ProjectionMode::Rebuild)
        .facet_tip
        .unwrap();
    assert_eq!(contents(db.facets.path(), tip), expected);
}
