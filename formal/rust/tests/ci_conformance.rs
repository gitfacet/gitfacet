//! CI cases from the Lean policy, replayed on the gateway's own `acl::workflow` functions, and
//! integrity of the merge protection cases. The web half runs in `web/lib/*formal.test.ts`.
use acl::push_policy::{check_push, needs_text, Change, Code, Entry, PushCommit, PushContext};
use acl::{
    caller_can_view_run, can_identities_dispatch_job, derive_secret_runner_repo,
    job_log_scope_folders, parse_workflow, validate_tree, workflow_changed_secret_dirs,
    workflow_digest, workflow_dir_or_root, workflow_variant_dir, Acl, JobSpec, TreeFile,
    ValidateOptions,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

type Files = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CiVectors {
    schema_version: u32,
    declarations: Vec<Declaration>,
    workflow_edits: Vec<WorkflowEdit>,
    dispatches: Vec<Dispatch>,
    claims: Vec<Claim>,
    log_views: Vec<LogView>,
}

#[derive(Deserialize)]
struct Declaration {
    id: String,
    folder: String,
    names: Vec<String>,
    files: Files,
    expected_valid: bool,
}

#[derive(Deserialize)]
struct WorkflowEdit {
    id: String,
    user: String,
    path: String,
    files: Files,
    old: Option<String>,
    new: Option<String>,
    expected_secret_dirs: Vec<String>,
    expected_verdict: String,
}

#[derive(Deserialize)]
struct Request {
    workflow_dir: String,
    job: String,
    trigger: String,
    identity: String,
    provenance: Vec<(String, String)>,
    approved: bool,
}

#[derive(Deserialize)]
struct Dispatch {
    id: String,
    files: Files,
    #[serde(flatten)]
    request: Request,
    expected: String,
    expected_scope: BTreeSet<String>,
}

#[derive(Deserialize, PartialEq)]
struct Runner {
    workspace: String,
    pool: String,
}

#[derive(Deserialize)]
struct Claim {
    id: String,
    dispatched_files: Files,
    files: Files,
    #[serde(flatten)]
    request: Request,
    provider: String,
    runner: Runner,
    claimant: Runner,
    status: String,
    deadline: u64,
    now: u64,
    expected_allowlist: Option<BTreeSet<String>>,
}

#[derive(Deserialize)]
struct LogView {
    id: String,
    files: Files,
    workflow_dir: String,
    scope: BTreeSet<String>,
    caller: String,
    expected: bool,
}

fn ci_vectors() -> CiVectors {
    let vectors: CiVectors =
        serde_json::from_str(include_str!("../../vectors/ci_policy.json")).unwrap();
    assert_eq!(vectors.schema_version, 1, "unsupported vector schema");
    vectors
}

fn acl(id: &str, files: &Files) -> Acl {
    Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())))
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The job named by a request, read from `main` only.
fn main_job(acl: &Acl, files: &Files, request: &Request) -> Option<JobSpec> {
    let dir = &request.workflow_dir;
    let path = format!("{dir}/.gitfacet/ci.yaml");
    parse_workflow(&path, files.get(&path)?, dir, acl)
        .ok()?
        .jobs
        .remove(&request.job)
}

fn identities(request: &Request) -> Vec<String> {
    let recorded = !request.approved && request.trigger != "push:main";
    let pushers = request.provenance.iter().map(|(_, who)| who.clone());
    std::iter::once(request.identity.clone())
        .chain(pushers.filter(|_| recorded))
        .collect()
}

#[test]
fn secret_declarations() {
    let cases = ci_vectors().declarations;
    assert_eq!(cases.len(), 21);
    for c in cases {
        let tree: Vec<TreeFile> = c
            .files
            .iter()
            .map(|(path, text)| TreeFile {
                path: path.clone(),
                size: text.len() as u64,
                text: Some(text.clone()),
                is_symlink: false,
                is_submodule: false,
            })
            .collect();
        let report = validate_tree(&tree, &ValidateOptions::default());
        assert_eq!(
            report.valid, c.expected_valid,
            "{}: {:?}",
            c.id, report.issues
        );
        // The loader that serves reads refuses them too, not only the push validator.
        let loaded = Acl::from_files(c.files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
        assert_eq!(loaded.is_ok(), c.expected_valid, "{}: {loaded:?}", c.id);
        if report.valid {
            let declared = &acl(&c.id, &c.files).perms[&c.folder].folder.secrets_ci;
            assert_eq!(declared, &c.names.into_iter().collect(), "{}", c.id);
        }
    }
}

#[test]
fn workflow_edits() {
    let cases = ci_vectors().workflow_edits;
    assert_eq!(cases.len(), 15);
    for c in cases {
        let (old, new) = (c.old.as_deref(), c.new.as_deref());
        assert_eq!(
            workflow_changed_secret_dirs(old, new),
            c.expected_secret_dirs,
            "{}",
            c.id
        );
        let base = acl(&c.id, &c.files);
        let upstream_paths: Vec<_> = c.files.keys().cloned().collect();
        let entry = |text: &str, id: usize| Entry {
            mode: 0o100644,
            oid: format!("{id:040x}"),
            size: text.len() as u64,
            text: needs_text(&c.path).then(|| text.to_owned()),
        };
        let refusals = check_push(
            &PushContext {
                user: &c.user,
                base: &base,
                base_rights: &c.files,
                upstream_paths: &upstream_paths,
                max_file_bytes: 1_048_576,
            },
            &[PushCommit {
                id: format!("{:040x}", 1),
                changes: vec![Change {
                    path: c.path.clone(),
                    old: old.map(|t| entry(t, 2)),
                    new: new.map(|t| entry(t, 3)),
                }],
            }],
        );
        let codes: Vec<Code> = refusals.iter().map(|r| r.code).collect();
        let expected: &[Code] = match c.expected_verdict.as_str() {
            "accepted" => &[],
            "unauthorized" => &[Code::Unauthorized],
            "format" => &[Code::Format],
            other => panic!("{}: unknown verdict {other}", c.id),
        };
        assert_eq!(codes, expected, "{}: {refusals:?}", c.id);
    }
}

#[test]
fn dispatches() {
    let cases = ci_vectors().dispatches;
    assert_eq!(cases.len(), 19);
    for c in cases {
        let acl = acl(&c.id, &c.files);
        let job = main_job(&acl, &c.files, &c.request).unwrap();
        let dir = &c.request.workflow_dir;
        assert_eq!(
            job_log_scope_folders(&acl, dir, &job),
            c.expected_scope,
            "{}",
            c.id
        );
        let allows = |who: &[String]| can_identities_dispatch_job(&acl, dir, &job, who);
        let everyone = identities(&c.request);
        // The gateway decides rights only. Provenance and minutes belong to the web service.
        match c.expected.as_str() {
            "queued" | "quota_exceeded" => assert!(allows(&everyone), "{}", c.id),
            "missing_provenance" => assert!(allows(&everyone[..1]), "{}", c.id),
            "dispatch_unauthorized" => assert!(!allows(&everyone), "{}", c.id),
            other => panic!("{}: unknown outcome {other}", c.id),
        }
    }
}

/// Every folder of at most six characters over the alphabet that the rule distinguishes.
#[test]
fn workflow_folders_are_confined() {
    let mut folders = vec![String::new()];
    let mut from = 0;
    for _ in 0..6 {
        let level = folders[from..].to_vec();
        from = folders.len();
        folders.extend(
            level
                .iter()
                .flat_map(|f| "./orga".chars().map(move |c| format!("{f}{c}"))),
        );
    }
    assert_eq!(folders.len(), 55_987);
    let mut accepted = 0;
    for folder in folders {
        let path = format!("{folder}/.gitfacet/ci.yaml");
        let parts: Vec<&str> = folder.split('/').collect();
        let confined = parts[0] != ".org" && !parts.iter().any(|p| ["", ".", ".."].contains(p));
        let expected = confined.then_some(folder.as_str());
        assert_eq!(workflow_dir_or_root(&path), expected, "{path}");
        assert_eq!(workflow_variant_dir(&path).as_deref(), expected, "{path}");
        accepted += usize::from(confined);
    }
    assert!(accepted > 1_000);
    assert_eq!(workflow_dir_or_root(".gitfacet/ci.yaml"), Some(""));
}

/// All 16,384 spellings: one is canonical, the others resolve to the same folder for
/// authorization and are never read as a workflow.
#[test]
fn case_variants_never_pass_for_the_canonical_path() {
    let canonical = ".gitfacet/ci.yaml";
    let letters: Vec<usize> = (0..canonical.len())
        .filter(|i| canonical.as_bytes()[*i].is_ascii_alphabetic())
        .collect();
    assert_eq!(letters.len(), 14);
    for prefix in ["", "app/"] {
        for mask in 0u32..1 << letters.len() {
            let mut spelling = canonical.as_bytes().to_vec();
            for (bit, at) in letters.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    spelling[*at].make_ascii_uppercase();
                }
            }
            let path = format!("{prefix}{}", String::from_utf8(spelling).unwrap());
            let folder = prefix.trim_end_matches('/');
            assert_eq!(workflow_variant_dir(&path).as_deref(), Some(folder));
            assert_eq!(workflow_dir_or_root(&path).is_some(), mask == 0, "{path}");
        }
    }
}

/// Two jobs, each absent or one of six definitions, on both sides of an edit.
#[test]
fn changed_secret_dirs_are_symmetric_and_complete() {
    type Job = Option<(Option<&'static str>, u8)>;
    let mut jobs: Vec<Job> = vec![None];
    for secret in [None, Some("vault"), Some("prod")] {
        jobs.extend([0, 1].map(|command| Some((secret, command))));
    }
    let files: Vec<[Job; 2]> = jobs
        .iter()
        .flat_map(|a| jobs.iter().map(move |b| [*a, *b]))
        .collect();
    let text = |file: &[Job; 2]| {
        let mut out = String::from("version: 1\njobs:\n");
        for (id, job) in ["a", "b"].iter().zip(file) {
            if let Some((secret, command)) = job {
                out += &format!("  {id}:\n    run: [make {command}]\n");
                out += &secret.map_or(String::new(), |s| format!("    secrets_from: {s}\n"));
            }
        }
        out
    };
    for old in &files {
        for new in &files {
            let expected: BTreeSet<&str> = (0..2)
                .filter(|i| old[*i] != new[*i])
                .flat_map(|i| [old[i], new[i]])
                .filter_map(|job| job?.0)
                .collect();
            let changed = workflow_changed_secret_dirs(Some(&text(old)), Some(&text(new)));
            assert!(
                changed.iter().map(String::as_str).eq(expected),
                "{old:?} {new:?}"
            );
        }
    }
}

/// `valid_job_id` is private, so its bounds are enumerated through the parser instead of Kani.
#[test]
fn job_ids_are_bounded() {
    let case = &ci_vectors().dispatches[0];
    let acl = acl(&case.id, &case.files);
    let accepts = |id: &str| {
        let text = format!(
            "version: 1\njobs:\n  {}: {{on: push:main, as: agent-ci, run: [make]}}\n",
            serde_json::to_string(id).unwrap()
        );
        parse_workflow("app/.gitfacet/ci.yaml", &text, "app", &acl).is_ok()
    };
    for c in (0u8..128).map(char::from) {
        let first = c.is_ascii_lowercase() || c.is_ascii_digit();
        assert_eq!(accepts(&c.to_string()), first, "{c:?} first");
        let later = first || matches!(c, '.' | '_' | '-');
        assert_eq!(accepts(&format!("a{c}")), later, "{c:?} later");
    }
    assert!(!accepts("") && !accepts("é") && !accepts("aé"));
    assert!(accepts(&"a".repeat(64)) && !accepts(&"a".repeat(65)));
}

/// The gateway has no claim endpoint. This composes its primitives in the documented order.
#[test]
fn claims() {
    let cases = ci_vectors().claims;
    assert_eq!(cases.len(), 22);
    for c in cases {
        let dir = &c.request.workflow_dir;
        let before = acl(&c.id, &c.dispatched_files);
        let now = acl(&c.id, &c.files);
        let dispatched = main_job(&before, &c.dispatched_files, &c.request).unwrap();
        let names = |acl: &Acl, job: &JobSpec| -> BTreeSet<String> {
            let folder = job.secrets_from.as_ref().and_then(|d| acl.perms.get(d));
            folder
                .map(|p| p.folder.secrets_ci.clone())
                .unwrap_or_default()
        };
        let digest = |acl: &Acl, job: &JobSpec| {
            let bound = (c.provider == "fly").then(|| names(acl, job));
            (workflow_digest(job), bound)
        };
        let runner = |r: &Runner| derive_secret_runner_repo(&r.workspace, "repo", &r.pool);
        let accepted = main_job(&now, &c.files, &c.request).filter(|job| {
            c.status == "queued"
                && c.now <= c.deadline
                && runner(&c.claimant) == runner(&c.runner)
                && digest(&now, job) == digest(&before, &dispatched)
                && job_log_scope_folders(&now, dir, job).is_subset(&job_log_scope_folders(
                    &before,
                    dir,
                    &dispatched,
                ))
                && can_identities_dispatch_job(&now, dir, job, &identities(&c.request))
        });
        assert_eq!(
            accepted.map(|job| names(&now, &job)),
            c.expected_allowlist,
            "{}",
            c.id
        );
    }
}

#[test]
fn log_views() {
    let cases = ci_vectors().log_views;
    assert_eq!(cases.len(), 7);
    for c in cases {
        assert_eq!(
            caller_can_view_run(&acl(&c.id, &c.files), &c.workflow_dir, &c.scope, &c.caller),
            c.expected,
            "{}",
            c.id
        );
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeVectors {
    schema_version: u32,
    merges: Vec<Merge>,
    path_checks: Vec<PathCheck>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Merge {
    id: String,
    policy: MergePolicy,
    opener: String,
    revision: String,
    evidence: Evidence,
    diff: Vec<FileEdit>,
    history: Vec<Vec<FileEdit>>,
    reviews: Vec<Review>,
    checks: Vec<Check>,
    threads: Vec<Thread>,
    expected: String,
    expected_v1: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MergePolicy {
    enabled: bool,
    protected_paths: Vec<String>,
    require_third_party_approval: bool,
    require_green_ci: bool,
    required_approvals: usize,
    require_resolved_threads: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    base: String,
    head: String,
    target: String,
    images: BTreeMap<String, BTreeSet<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEdit {
    old: Option<String>,
    new: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    author: String,
    revision: String,
    opinion: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    conclusion: Option<String>,
    inputs: Evidence,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Thread {
    inline: bool,
    resolved: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathCheck {
    pattern: String,
    path: String,
    expected: bool,
}

/// The gateway has no merge protection. Check that the shared cases are well formed and that
/// each allowed merge carries the facts the theorems promise.
#[test]
fn merge_protection_vector_integrity() {
    let vectors: MergeVectors =
        serde_json::from_str(include_str!("../../vectors/merge_protection.json")).unwrap();
    assert_eq!(vectors.schema_version, 1, "unsupported vector schema");
    assert_eq!((vectors.merges.len(), vectors.path_checks.len()), (45, 24));

    let mut ids = BTreeSet::new();
    let mut verdicts = BTreeSet::new();
    let object = |s: &str| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
    for m in &vectors.merges {
        assert!(ids.insert(&m.id), "duplicate {}", m.id);
        verdicts.insert(m.expected.as_str());
        for e in m.checks.iter().map(|c| &c.inputs).chain([&m.evidence]) {
            let tips = [&e.base, &e.head, &e.target];
            assert!(tips.into_iter().chain(e.images.keys()).all(|s| object(s)));
        }
        let edits = m.diff.iter().chain(m.history.iter().flatten());
        for edit in edits {
            assert!(edit.old.is_some() || edit.new.is_some(), "{}", m.id);
        }
        // The generalized policy only tightens v1.
        assert!(
            m.expected_v1 == "allowed" || m.expected == m.expected_v1,
            "{}",
            m.id
        );
        if m.policy.enabled && m.expected == "allowed" && !m.reviews.is_empty() {
            let current = |r: &&Review| r.revision == m.revision && r.opinion == "approve";
            let approvers: BTreeSet<_> = m
                .reviews
                .iter()
                .filter(current)
                .map(|r| &r.author)
                .filter(|a| **a != m.opener)
                .collect();
            assert!(approvers.len() >= m.policy.required_approvals, "{}", m.id);
            assert!(
                !m.policy.require_third_party_approval || !approvers.is_empty(),
                "{}",
                m.id
            );
            let green = m.checks.iter().any(|c| {
                c.conclusion.as_deref() == Some("success") && c.inputs.head == m.evidence.head
            });
            assert!(!m.policy.require_green_ci || green, "{}", m.id);
            let settled = m.threads.iter().all(|t| !t.inline || t.resolved);
            assert!(!m.policy.require_resolved_threads || settled, "{}", m.id);
        }
        assert_eq!(
            m.expected == "invalid_policy",
            m.policy.enabled && m.policy.protected_paths.is_empty(),
            "{}",
            m.id
        );
    }
    assert_eq!(
        verdicts,
        BTreeSet::from([
            "allowed",
            "approval_required",
            "ci_required",
            "invalid_policy",
            "threads_unresolved"
        ])
    );
    let distinct: BTreeSet<_> = vectors
        .path_checks
        .iter()
        .map(|c| (&c.pattern, &c.path))
        .collect();
    assert_eq!(distinct.len(), vectors.path_checks.len());
    assert!(vectors.path_checks.iter().any(|c| c.expected));
    assert!(vectors.path_checks.iter().any(|c| !c.expected));
}
