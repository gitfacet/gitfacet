//! One live kernel per test binary. Hold the lock across both halves of each exchange
//! so concurrently scheduled properties cannot consume each other's responses.
use acl::push_policy::{
    check_branch_push, check_push, needs_text, Change, Entry, PushCommit, PushContext,
};
use acl::{
    caller_can_view_run, can_identities_dispatch_job, job_log_scope_folders, parse_workflow,
    workflow_changed_secret_dirs, Acl, PeriodError, RightsHistory, RightsState, Role,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

struct Oracle {
    child: Child,
    replies: BufReader<ChildStdout>,
}

impl Oracle {
    fn start() -> Self {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../lean/.lake/build/bin/eval-oracle");
        let mut child = Command::new(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| {
                panic!(
                    "cannot start {}: {e}; run lake build in formal/lean",
                    path.display()
                )
            });
        let replies = BufReader::new(child.stdout.take().unwrap());
        Self { child, replies }
    }
}

fn evaluate(request: Value) -> Value {
    static ORACLE: OnceLock<Mutex<Oracle>> = OnceLock::new();
    let mut oracle = ORACLE
        .get_or_init(|| Mutex::new(Oracle::start()))
        .lock()
        .unwrap();
    let input = oracle.child.stdin.as_mut().unwrap();
    writeln!(input, "{request}").unwrap();
    input.flush().unwrap();
    let mut reply = String::new();
    assert_ne!(
        oracle.replies.read_line(&mut reply).unwrap(),
        0,
        "oracle exited during {request}"
    );
    let result: Value = serde_json::from_str(&reply).expect("malformed oracle reply");
    assert!(result.get("error").is_none(), "{request}: {result}");
    result
}

type Files = BTreeMap<String, String>;

// Serialize the very same inputs as versioned ACL files for the production parser.
// JSON is a YAML subset. Empty override maps are omitted for the push wire format.
fn policy_files(acl: &Value) -> Files {
    let mut files = Files::new();
    let mut identities = json!({});
    for entry in acl["directory"].as_array().unwrap() {
        identities[entry["name"].as_str().unwrap()] =
            json!({"type": entry["kind"], "sub": entry["sub"]});
    }
    files.insert(
        ".org/identities.yaml".into(),
        json!({"version":3,"identities":identities}).to_string(),
    );
    for (group, members) in acl["groups"].as_object().unwrap() {
        files.insert(
            format!(".org/groups/{group}.yaml"),
            json!({"version":1,"members":members}).to_string(),
        );
    }
    for (dir, perm) in acl["perms"].as_object().unwrap() {
        let mut body = perm.clone();
        body["version"] = json!(2);
        if body["files"].as_object().unwrap().is_empty() {
            body.as_object_mut().unwrap().remove("files");
        }
        let path = if dir.is_empty() {
            ".permissions".into()
        } else {
            format!("{dir}/.permissions")
        };
        files.insert(path, body.to_string());
    }
    files
}

fn parse(acl: &Value) -> Acl {
    let files = policy_files(acl);
    Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap()
}

fn policy(grants: Value) -> Value {
    json!({
        "directory": [
            {"name":"agent-ci","kind":"service","sub":"mch_ci"},
            {"name":"alice","kind":"user","sub":"user_alice"},
            {"name":"bob","kind":"user","sub":"user_bob"}
        ],
        "groups":{"eng":["bob","agent-ci"]},
        "perms":{"":{"inherit":true,"grants":grants,"files":{}}}
    })
}

fn role(role: Option<Role>) -> &'static str {
    match role {
        Some(Role::Admin) => "admin",
        Some(Role::Write) => "write",
        Some(Role::Read) => "read",
        None => "none",
    }
}

fn grants() -> impl Strategy<Value = Value> {
    // Direct or named-group service administration is invalid at parse time.
    // @all: admin instead exercises the resolver's service cap.
    (0u8..4, 0u8..3, 0u8..4, 0u8..3).prop_map(|(all, eng, bob, service)| {
        let mut map = json!({});
        for (name, rank) in [
            ("@all", all),
            ("@eng", eng),
            ("bob", bob),
            ("agent-ci", service),
        ] {
            if rank > 0 {
                map[name] = json!(["none", "read", "write", "admin"][rank as usize]);
            }
        }
        map
    })
}

fn nested_policy() -> impl Strategy<Value = (Value, String)> {
    let level = (
        "[a-z]{1,5}",
        any::<bool>(),
        grants(),
        any::<bool>(),
        grants(),
    );
    (grants(), prop::collection::vec(level, 1..=3)).prop_map(|(root, levels)| {
        let mut acl = policy(root);
        let mut dir = String::new();
        for (name, inherit, grants, file_inherit, file_grants) in levels {
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(&name);
            acl["perms"][&dir] = json!({
                "inherit":inherit,"grants":grants,
                "files":{"note.txt":{"inherit":file_inherit,"grants":file_grants}}
            });
        }
        (acl, dir)
    })
}

fn history_start(states: &[Value], path: &str) -> Option<usize> {
    let history = RightsHistory {
        from_root: true,
        moves: vec![],
        states: states
            .iter()
            .enumerate()
            .map(|(i, acl)| RightsState {
                commit: format!("{:040x}", i + 1),
                acl: (!acl.is_null()).then(|| Arc::new(parse(acl))),
            })
            .collect(),
    };
    let view = history.view_native("bob");
    if states.last().unwrap().is_null() {
        assert_eq!(view, Err(PeriodError::InvalidHead));
        return None;
    }
    let view = view.unwrap()?;
    let rule = view.periods.iter().find(|r| r.matches_path(path))?;
    Some(rule.start_main.as_ref().map_or(0, |id| {
        history.states.iter().position(|s| &s.commit == id).unwrap()
    }))
}

fn entry(path: &str, content: &str, id: usize) -> Entry {
    Entry {
        mode: 0o100644,
        oid: format!("{id:040x}"),
        size: content.len() as u64,
        text: needs_text(path).then(|| content.to_owned()),
    }
}

// One normalized edit per commit. Candidate policy and changed bytes always agree.
// Use ordinary, collision-free paths so Git format checks are outside the comparison.
fn push(base: &Value, user: &str, side: bool, edits: &[(&str, Option<&Value>)]) -> bool {
    let acl = parse(base);
    let rights = policy_files(base);
    let mut files = rights.clone();
    for (path, _) in edits {
        if !path.ends_with("/new.txt") {
            files
                .entry((*path).into())
                .or_insert_with(|| format!("original {path}"));
        }
    }
    let paths: Vec<_> = files.keys().cloned().collect();
    let ctx = PushContext {
        user,
        base: &acl,
        base_rights: &rights,
        upstream_paths: &paths,
        max_file_bytes: 1_048_576,
    };
    let mut commits = vec![];
    let mut requests = vec![];
    for (i, &(path, candidate)) in edits.iter().enumerate() {
        let text = candidate.map_or_else(
            || format!("update {i}"),
            |next| policy_files(next)[path].clone(),
        );
        let old = files.insert(path.into(), text.clone());
        let kind = if old.is_some() { "modify" } else { "create" };
        requests.push(json!({"ops":[{"path":path,"kind":kind}],"candidate":candidate}));
        commits.push(PushCommit {
            id: format!("{:040x}", i + 1),
            changes: vec![Change {
                path: path.into(),
                old: old.as_ref().map(|s| entry(path, s, 2 * i + 1)),
                new: Some(entry(path, &text, 2 * i + 2)),
            }],
        });
    }
    let branch = if side {
        "refs/heads/feature"
    } else {
        "refs/heads/main"
    };
    let refusals = if side {
        let visible = paths
            .iter()
            .map(String::as_str)
            .filter(|p| acl.file_role(user, p).is_some())
            .collect();
        check_branch_push(&ctx, &commits, branch, &paths, &visible)
    } else {
        check_push(&ctx, &commits)
    };
    let response = evaluate(json!({
        "op":"push","base_acl":base,"user":user,"branch":branch,
        "default_branch":"refs/heads/main","commits":requests
    }));
    assert_eq!(
        response,
        json!({"accepted":refusals.is_empty()}),
        "{branch} {user} {edits:?}: {refusals:?}"
    );
    refusals.is_empty()
}

/// JSON is a YAML subset, so the oracle's job list is also the gateway's workflow file.
fn workflow_text(jobs: &[Value]) -> String {
    let mut by_id = json!({});
    for job in jobs {
        let mut body = job.clone();
        let id = body.as_object_mut().unwrap().remove("id").unwrap();
        if body["secrets_from"].is_null() {
            body.as_object_mut().unwrap().remove("secrets_from");
        }
        if body["paths"] == json!([]) {
            body.as_object_mut().unwrap().remove("paths");
        }
        by_id[id.as_str().unwrap()] = body;
    }
    json!({"version":1,"jobs":by_id}).to_string()
}

fn ci_job(id: &str, secrets_from: Option<&str>, command: u8) -> Value {
    json!({"id":id,"on":["push:branch"],"paths":[],"as":"agent-ci","secrets_from":secrets_from,
           "run":[format!("make {command}")],"timeout_minutes":15})
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn acl_resolution((input, dir) in nested_policy()) {
        let acl = parse(&input);
        for user in ["bob", "agent-ci"] {
            let rule = acl.compile_native(user).unwrap();
            for path in [format!("{dir}/note.txt"), format!("{dir}/other.txt")] {
                let rust = json!({
                    "dir_role":role(acl.dir_role(user, &path)),
                    "file_role":role(acl.file_role(user, &path)),
                    "is_repo_admin":acl.is_admin(user),
                    "compiled_matches":rule.as_ref().is_some_and(|r| r.matches_path(&path))
                });
                prop_assert_eq!(evaluate(json!({"op":"acl","acl":input,"user":user,"path":path})), rust);
            }
        }
    }

    #[test]
    fn history_periods(events in prop::collection::vec(0u8..4, 2..=4), name in "[a-z]{1,5}") {
        let path = format!("{name}/note.txt");
        let states: Vec<_> = events.iter().map(|event| match event {
            0 => Value::Null,
            1 => policy(json!({"alice":"admin"})),
            2 => policy(json!({"alice":"admin","@eng":"read"})),
            _ => {
                let mut acl = policy(json!({"alice":"admin","bob":"write"}));
                acl["perms"][&name] = json!({"inherit":true,"grants":{},"files":{"note.txt":{"inherit":false,"grants":{}}}});
                acl
            }
        }).collect();
        let rust = history_start(&states, &path);
        prop_assert_eq!(evaluate(json!({"op":"periods","states":states,"user":"bob","path":path})),
                        json!({"period_start":rust}));
    }

    #[test]
    fn projection_noninterference((mut input, dir) in nested_policy(),
        blobs in prop::collection::vec((any::<bool>(), "[a-zA-Z0-9]{0,16}"), 1..=10)) {
        // Every pair contains a visible and a hidden witness, even after shrinking.
        input["perms"]["private"] = json!({"inherit":false,"grants":{},"files":{}});
        input["perms"]["visible"] = json!({"inherit":false,"grants":{"bob":"read"},"files":{}});
        let native = parse(&input).compile_native("bob").unwrap().unwrap();
        let mut tree = vec![json!({"path":"visible/ref","content":"keep"}),json!({"path":"private/ref","content":"before"}),
                            json!({"path":format!("{dir}/note.txt"),"content":"override"})];
        for (i, (hidden, content)) in blobs.iter().enumerate() {
            let folder = if *hidden { "private" } else { &dir };
            tree.push(json!({"path":format!("{folder}/item{i}"),"content":content}));
        }
        let mut alternate = tree.clone();
        alternate[1]["content"] = json!("after");
        alternate.push(json!({"path":"private/new","content":"added"}));
        let mut first = None;
        for leaves in [tree, alternate] {
            let projected: Vec<_> = leaves.iter().filter(|leaf| native.matches_path(leaf["path"].as_str().unwrap())).collect();
            let reply = evaluate(json!({"op":"projection","acl":input,"user":"bob","tree":leaves}));
            prop_assert_eq!(&reply, &json!({"projected":projected}));
            if let Some(previous) = &first { prop_assert_eq!(&reply, previous); }
            first = Some(reply);
        }
    }

    #[test]
    fn sequential_push(side in any::<bool>(), admin in any::<bool>(), group in any::<bool>(),
        create in any::<bool>(), role in prop::sample::select(vec!["read","write","admin"]),
        folder in "[a-z]{1,5}") {
        let mut base = policy(json!({"alice":"admin","bob":role}));
        base["perms"]["private"] = json!({"inherit":false,"grants":{},"files":{}});
        base["perms"]["public"] = json!({"inherit":false,"grants":{"alice":"write","bob":"write"},"files":{}});
        let user = if admin { "alice" } else { "bob" };
        let ordinary = format!("{folder}/{}", if create { "new.txt" } else { "note.txt" });
        let mut candidate = base.clone();
        let metadata = if group {
            candidate["groups"]["eng"] = json!(["alice"]);
            ".org/groups/eng.yaml"
        } else {
            candidate["perms"][""]["grants"] = json!({"alice":"read","bob":"admin"});
            ".permissions"
        };
        // Require both outcomes for each branch, independent of generator distribution.
        for branch in [side, !side] {
            prop_assert!(push(&base, user, branch, &[("public/write.txt", None)]));
            prop_assert!(!push(&base, user, branch, &[("private/hidden.txt", None)]));
            push(&base, user, branch, &[(&ordinary, None)]);
            push(&base, user, branch, &[(metadata, Some(&candidate)), (&ordinary, None)]);
        }
    }

    #[test]
    fn ci_dispatch_and_logs((mut input, dir) in nested_policy(),
        pushers in prop::collection::vec(prop::sample::select(vec!["alice","bob","agent-ci"]), 0..=2),
        identity in prop::sample::select(vec!["alice","bob"]), viewer in prop::sample::select(vec!["alice","bob"]),
        secret in any::<bool>(), approved in any::<bool>(), used in 0u32..=20) {
        // The closed secret folder is always valid for production: a human admin, never @all.
        input["perms"]["vault"] = json!({"inherit":false,"grants":{"alice":"admin","agent-ci":"read"},"files":{}});
        for scope in ["", dir.as_str()] {
            input["perms"][scope]["grants"]["alice"] = json!("admin");
        }
        let mut files = policy_files(&input);
        let vault = files.get_mut("vault/.permissions").unwrap();
        let mut body: Value = serde_json::from_str(vault).unwrap();
        body["secrets"] = json!({"ci":["TOKEN"]});
        *vault = body.to_string();
        let acl = Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();

        let job = ci_job("deploy", secret.then_some("vault"), 0);
        let path = format!("{dir}/.gitfacet/ci.yaml");
        let parsed = parse_workflow(&path, &workflow_text(std::slice::from_ref(&job)), &dir, &acl).unwrap();
        let spec = &parsed.jobs["deploy"];
        let provenance: Vec<_> = pushers.iter().enumerate().map(|(i, who)| (format!("c{i}"), *who)).collect();
        let commits: Vec<_> = provenance.iter().map(|(commit, _)| commit).collect();
        let allows = |who: &[&str]| {
            let who: Vec<String> = who.iter().map(|w| w.to_string()).collect();
            can_identities_dispatch_job(&acl, &dir, spec, &who)
        };
        let outcome = if !allows(&[identity]) {
            "dispatch_unauthorized"
        } else if !approved && commits.is_empty() {
            "missing_provenance"
        } else if !approved && !allows(&pushers) {
            "dispatch_unauthorized"
        } else if used + 15 > 30 {
            "quota_exceeded"
        } else {
            "queued"
        };
        let scope = job_log_scope_folders(&acl, &dir, spec);
        let reply = evaluate(json!({
            "op":"ci_dispatch","acl":input,"user":viewer,"workflow_dir":dir,"job":job,
            "trigger":"push:branch","identity":identity,"commits":commits,"provenance":provenance,
            "truncated":false,"approved":approved,"used_minutes":used,"minute_limit":30
        }));
        prop_assert_eq!(reply, json!({
            "outcome":outcome,"scope":scope,
            "viewer_reads_log":caller_can_view_run(&acl, &dir, &scope, viewer)
        }));
    }

    #[test]
    fn ci_secret_dirs(sides in prop::array::uniform2(prop::collection::btree_map("[ab]",
        (prop::option::of(prop::sample::select(vec!["vault","prod"])), 0u8..2), 0..=2))) {
        let [old, new] = sides.map(|jobs| -> Vec<Value> {
            jobs.iter().map(|(id, (secret, command))| ci_job(id, *secret, *command)).collect()
        });
        let text = |jobs: &[Value]| (!jobs.is_empty()).then(|| workflow_text(jobs));
        let dirs = workflow_changed_secret_dirs(text(&old).as_deref(), text(&new).as_deref());
        prop_assert_eq!(evaluate(json!({"op":"ci_secret_dirs","old":old,"new":new})), json!({"secret_dirs":dirs}));
    }
}

/// The oracle answers the shared cases as exported, for both versions of the policy.
#[test]
fn merge_protection_oracle_matches_vectors() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../vectors/merge_protection.json")).unwrap();
    for case in vectors["merges"].as_array().unwrap() {
        let mut request = case.clone();
        request["op"] = json!("merge_protection");
        assert_eq!(
            evaluate(request),
            json!({"verdict":case["expected"],"verdict_v1":case["expected_v1"]}),
            "{}",
            case["id"]
        );
    }
}
