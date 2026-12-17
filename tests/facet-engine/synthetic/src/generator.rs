use crate::matrix::{facets, persons, GrantRevokeEvent, Manifest, MoveEvent};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha20Rng;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FORMAT: u32 = 1;
const EPOCH: i64 = 1_767_258_000;

#[derive(Debug)]
pub struct Generated {
    pub manifest: Manifest,
    pub repo: PathBuf,
}

struct Importer {
    child: std::process::Child,
    next_mark: u32,
    blobs: BTreeMap<Vec<u8>, u32>,
    paths: BTreeMap<String, u32>,
}

impl Importer {
    fn new(repo: &Path) -> io::Result<Self> {
        let child = Command::new("git")
            .args(["-C", repo.to_str().unwrap(), "fast-import", "--quiet", "--done"])
            .stdin(Stdio::piped())
            .spawn()?;
        Ok(Self { child, next_mark: 1, blobs: BTreeMap::new(), paths: BTreeMap::new() })
    }

    fn stdin(&mut self) -> &mut std::process::ChildStdin {
        self.child.stdin.as_mut().expect("fast-import stdin")
    }

    fn blob(&mut self, data: &[u8], deduplicate: bool) -> io::Result<u32> {
        if deduplicate {
            if let Some(mark) = self.blobs.get(data) {
                return Ok(*mark);
            }
        }
        let mark = self.next_mark;
        self.next_mark += 1;
        let w = self.stdin();
        writeln!(w, "blob")?;
        writeln!(w, "mark :{mark}")?;
        writeln!(w, "data {}", data.len())?;
        w.write_all(data)?;
        w.write_all(b"\n")?;
        if deduplicate {
            self.blobs.insert(data.to_vec(), mark);
        }
        Ok(mark)
    }

    fn commit(&mut self, message: &str, changes: &[Change], timestamp: i64) -> io::Result<()> {
        {
            let w = self.stdin();
            writeln!(w, "commit refs/heads/main")?;
            writeln!(w, "author Synthetic Facet Generator <generator@example.test> {timestamp} +0000")?;
            writeln!(w, "committer Synthetic Facet Generator <generator@example.test> {timestamp} +0000")?;
            writeln!(w, "data {}", message.len())?;
            w.write_all(message.as_bytes())?;
            w.write_all(b"\n")?;
            for change in changes {
                match change {
                    Change::Set { path, mark } => writeln!(w, "M 100644 :{mark} {path}")?,
                    Change::Delete { path } => writeln!(w, "D {path}")?,
                    Change::Rename { from, to } => writeln!(w, "R {from} {to}")?,
                }
            }
            w.write_all(b"\n")?;
        }
        for change in changes {
            match change {
                Change::Set { path, mark } => { self.paths.insert(path.clone(), *mark); }
                Change::Delete { path } => { self.paths.remove(path); }
                Change::Rename { from, to } => {
                    if let Some(mark) = self.paths.remove(from) { self.paths.insert(to.clone(), mark); }
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        self.stdin().write_all(b"done\n")?;
        drop(self.child.stdin.take());
        let status = self.child.wait()?;
        if status.success() { Ok(()) } else { Err(io::Error::other("git fast-import failed")) }
    }
}

enum Change {
    Set { path: String, mark: u32 },
    Delete { path: String },
    Rename { from: String, to: String },
}

fn identities_yaml(people: &[String], bound: bool) -> String {
    let mut out = String::from("version: 3\nidentities:\n");
    for person in people {
        out.push_str(&format!("  {person}:\n"));
        if person == "admin" {
            out.push_str("    admin: true\n    iss: https://issuer.example.test\n    sub: admin-sub\n    email: admin@example.test\n");
        } else if person == "person0498" && !bound {
            out.push_str("    email: pending0498@example.test\n");
        } else {
            let sub = if person == "person0499" && bound { "reassigned-sub" } else { person };
            out.push_str(&format!("    iss: https://issuer.example.test\n    sub: oidc-{sub}\n    email: {person}@example.test\n"));
        }
    }
    out
}

fn group_yaml(members: &[String]) -> String {
    let mut out = String::from("version: 1\nmembers:\n");
    for member in members { out.push_str(&format!("  - {member}\n")); }
    out
}

fn permissions(inherit: bool, grants: &[(&str, &str)]) -> String {
    let mut out = format!("version: 2\ninherit: {}\ngrants:\n", if inherit { "true" } else { "false" });
    for (name, role) in grants {
        if name.starts_with('@') {
            out.push_str(&format!("  \"{name}\": {role}\n"));
        } else {
            out.push_str(&format!("  {name}: {role}\n"));
        }
    }
    out
}

fn shared_permissions(people: &[String], count: usize, include_files: bool) -> String {
    let mut out = String::from("version: 2\ninherit: false\ngrants:\n");
    for person in people.iter().take(count) { out.push_str(&format!("  {person}: read\n")); }
    if include_files {
        out.push_str("files:\n");
        for person in people.iter().skip(1).take(100) {
            out.push_str(&format!("  private-{}.txt:\n    inherit: false\n    grants:\n      {person}: read\n", person));
        }
    }
    out
}

fn bench_permissions(people: &[String], count: usize) -> String {
    let mut out = String::from("version: 2\ninherit: false\ngrants:\n  \"@root-admins\": admin\n");
    for person in people.iter().take(count) {
        out.push_str(&format!("  {person}: read\n"));
    }
    out
}

fn marker(seed: u64, rng: &mut ChaCha20Rng, label: &str) -> String {
    let salt: u64 = rng.gen();
    format!("{label}-{:016x}-{:016x}\n", seed, salt)
}

fn add_blob(importer: &mut Importer, text: &str, deduplicate: bool) -> io::Result<u32> {
    importer.blob(text.as_bytes(), deduplicate)
}

fn add_set(importer: &mut Importer, changes: &mut Vec<Change>, path: &str, data: &str, deduplicate: bool) -> io::Result<()> {
    let mark = add_blob(importer, data, deduplicate)?;
    changes.push(Change::Set { path: path.to_string(), mark });
    Ok(())
}

fn commit_event(importer: &mut Importer, message: &str, changes: &mut Vec<Change>, event_index: &mut u64, special_commits: &mut u64) -> io::Result<u64> {
    let index = *event_index;
    *event_index += 1;
    importer.commit(message, changes, EPOCH + index as i64)?;
    *special_commits += 1;
    Ok(index)
}

pub fn generate(out: &Path, profile_name: &str, seed: u64) -> io::Result<Generated> {
    let profile = crate::matrix::profile(profile_name).ok_or_else(|| io::Error::other("unknown profile"))?;
    if out.exists() { fs::remove_dir_all(out)?; }
    fs::create_dir_all(out)?;
    let repo = out.join("repo.git");
    Command::new("git").args(["init", "--bare", "-b", "main", repo.to_str().unwrap()]).output()?;
    let people = persons();
    let specs = facets(seed, &people);
    let mut rng = ChaCha20Rng::seed_from_u64(seed);
    let mut importer = Importer::new(&repo)?;
    let mut initial = Vec::new();
    let mut secret_markers = Vec::new();
    add_set(&mut importer, &mut initial, ".org/identities.yaml", &identities_yaml(&people, false), true)?;
    let admin_group = group_yaml(&["admin".to_string()]);
    add_set(&mut importer, &mut initial, ".org/groups/root-admins.yaml", &admin_group, true)?;
    let engineering = people.iter().skip(1).take(100).cloned().collect::<Vec<_>>();
    let hr = people.iter().skip(101).take(100).cloned().collect::<Vec<_>>();
    let legal = people.iter().skip(201).take(100).cloned().collect::<Vec<_>>();
    let finance = people.iter().skip(301).take(99).cloned().collect::<Vec<_>>();
    let operations = people.iter().skip(1).step_by(5).cloned().collect::<Vec<_>>();
    for (name, members) in [("engineering", engineering.clone()), ("hr", hr.clone()), ("legal", legal.clone()), ("finance", finance.clone()), ("operations", operations.clone())] {
        add_set(&mut importer, &mut initial, &format!(".org/groups/{name}.yaml"), &group_yaml(&members), true)?;
    }
    let leads = engineering.iter().take(10).chain(hr.iter().take(10)).cloned().collect::<Vec<_>>();
    add_set(&mut importer, &mut initial, ".org/groups/team-leads.yaml", &group_yaml(&leads), true)?;
    add_set(&mut importer, &mut initial, ".permissions", &permissions(true, &[("@root-admins", "admin")]), true)?;
    add_set(&mut importer, &mut initial, "README.md", "Synthetic FacetEngine repository\n", true)?;
    for (folder, group) in [("engineering", "@engineering"), ("hr", "@hr"), ("legal", "@legal"), ("finance", "@finance"), ("operations", "@operations")] {
        add_set(&mut importer, &mut initial, &format!("{folder}/.permissions"), &permissions(false, &[(group, "write")]), true)?;
        add_set(&mut importer, &mut initial, &format!("{folder}/README.md"), &format!("{folder} team content\n"), true)?;
        add_set(&mut importer, &mut initial, &format!("{folder}/movable.txt"), "move-source-visible\n", true)?;
    }
    add_set(&mut importer, &mut initial, "cross-team/.permissions", &permissions(false, &[("@engineering", "read"), ("@hr", "read")]), true)?;
    add_set(&mut importer, &mut initial, "cross-team/public.txt", "engineering and hr shared content\n", true)?;
    add_set(&mut importer, &mut initial, "operations/deleted.txt", "delete-me\n", true)?;
    for (folder, count, files) in [("shared-10", 10, false), ("shared-100", 100, false), ("shared-500", 500, true)] {
        add_set(&mut importer, &mut initial, &format!("{folder}/.permissions"), &shared_permissions(&people, count, files), true)?;
        add_set(&mut importer, &mut initial, &format!("{folder}/public.txt"), &format!("{folder} public content\n"), true)?;
    }
    for (k, folder) in [(1, "bench-k1"), (10, "bench-k10"), (100, "bench-k100"), (500, "bench-k500")] {
        add_set(&mut importer, &mut initial, &format!("{folder}/.permissions"), &bench_permissions(&people, 0), true)?;
        add_set(&mut importer, &mut initial, &format!("{folder}/file.txt"), &format!("{folder} visible marker\n"), true)?;
        let secret = format!("{folder} secret marker seed={seed}\n");
        secret_markers.push(secret.clone());
        add_set(&mut importer, &mut initial, &format!("{folder}/secret.txt"), &secret, true)?;
        let _ = k;
    }
    for person in people.iter().skip(1).take(100) {
        let marker = format!("private marker for {person} seed={seed}\n");
        secret_markers.push(marker.clone());
        add_set(&mut importer, &mut initial, &format!("shared-500/private-{person}.txt"), &marker, true)?;
    }
    add_set(&mut importer, &mut initial, "closed-l1/.permissions", &permissions(false, &[("person0001", "read")]), true)?;
    add_set(&mut importer, &mut initial, "closed-l1/visible.txt", "closed level one\n", true)?;
    add_set(&mut importer, &mut initial, "closed-l1/closed-l2/.permissions", &permissions(false, &[("person0002", "read")]), true)?;
    add_set(&mut importer, &mut initial, "closed-l1/closed-l2/mid.txt", "closed level two\n", true)?;
    add_set(&mut importer, &mut initial, "closed-l1/closed-l2/closed-l3/.permissions", &permissions(false, &[("person0003", "read")]), true)?;
    add_set(&mut importer, &mut initial, "closed-l1/closed-l2/closed-l3/secret.txt", "hidden level three\n", true)?;
    add_set(&mut importer, &mut initial, "closed-l1/closed-l2/closed-l3/admin-only/.permissions", &permissions(false, &[("@root-admins", "admin")]), true)?;
    add_set(&mut importer, &mut initial, "closed-l1/closed-l2/closed-l3/admin-only/secret.txt", "admin-only nested level four secret\n", true)?;
    add_set(&mut importer, &mut initial, "hidden-only/secret.txt", "hidden-only content\n", true)?;
    secret_markers.push("hidden level three\n".into());
    secret_markers.push("admin-only nested level four secret\n".into());
    secret_markers.push("hidden-only content\n".into());
    for spec in &specs {
        add_set(&mut importer, &mut initial, &format!("{}/.permissions", spec.target_folder), &permissions(false, &[(&spec.person, "read")]), true)?;
        add_set(&mut importer, &mut initial, &format!("{}/marker.txt", spec.target_folder), &format!("facet marker {}\n", spec.name), true)?;
    }
    importer.commit("fixture: initial ACL, groups and 500 active facets", &initial, EPOCH)?;

    let mut event_index = 1u64;
    let mut grant_revoke_events = Vec::new();
    let mut reassignment_commits = Vec::new();
    let mut move_commits = Vec::new();
    let mut special_commits = 1u64;
    for (k, folder) in [(1, "bench-k1"), (10, "bench-k10"), (100, "bench-k100"), (500, "bench-k500")] {
        let affected_people = people.iter().take(k).cloned().collect::<Vec<_>>();
        let mut changes = Vec::new();
        let text = bench_permissions(&people, k);
        add_set(&mut importer, &mut changes, &format!("{folder}/.permissions"), &text, true)?;
        let idx = commit_event(&mut importer, &format!("rules: GRANT K={k}"), &mut changes, &mut event_index, &mut special_commits)?;
        grant_revoke_events.push(GrantRevokeEvent { action: "GRANT".into(), k, target_folder: folder.into(), commit_index: idx, impacted_facets: k, affected_people: affected_people.clone(), commit_oid: String::new() });
        let mut changes = Vec::new();
        let text = bench_permissions(&people, 0);
        add_set(&mut importer, &mut changes, &format!("{folder}/.permissions"), &text, true)?;
        let idx = commit_event(&mut importer, &format!("rules: REVOKE K={k}"), &mut changes, &mut event_index, &mut special_commits)?;
        grant_revoke_events.push(GrantRevokeEvent { action: "REVOKE".into(), k, target_folder: folder.into(), commit_index: idx, impacted_facets: k, affected_people, commit_oid: String::new() });
    }
    let mut changes = Vec::new();
    add_set(&mut importer, &mut changes, ".org/identities.yaml", &identities_yaml(&people, true), true)?;
    let idx = commit_event(&mut importer, "org: account reassignment and pending binding", &mut changes, &mut event_index, &mut special_commits)?;
    reassignment_commits.push(idx);
    let mut changes = Vec::new();
    add_set(&mut importer, &mut changes, ".org/identities.yaml", &identities_yaml(&people, false), true)?;
    let idx = commit_event(&mut importer, "org: restore pending identity", &mut changes, &mut event_index, &mut special_commits)?;
    reassignment_commits.push(idx);
    let mut changes = Vec::new();
    add_set(&mut importer, &mut changes, "engineering/README.md", "visible-only update\n", true)?;
    commit_event(&mut importer, "content: visible-only change", &mut changes, &mut event_index, &mut special_commits)?;
    let mut changes = vec![Change::Delete { path: "operations/deleted.txt".into() }];
    commit_event(&mut importer, "content: delete-only change", &mut changes, &mut event_index, &mut special_commits)?;
    let mut changes = Vec::new();
    add_set(&mut importer, &mut changes, "closed-l1/closed-l2/closed-l3/secret.txt", "hidden-only update\n", true)?;
    commit_event(&mut importer, "content: hidden-only change", &mut changes, &mut event_index, &mut special_commits)?;
    let mut changes = vec![Change::Rename { from: "engineering/movable.txt".into(), to: "closed-l1/closed-l2/closed-l3/moved.txt".into() }];
    let idx = commit_event(&mut importer, "move: visible to hidden", &mut changes, &mut event_index, &mut special_commits)?;
    move_commits.push(MoveEvent { direction: "visible-to-hidden".into(), from: "engineering/movable.txt".into(), to: "closed-l1/closed-l2/closed-l3/moved.txt".into(), commit_index: idx });
    let mut changes = vec![Change::Rename { from: "closed-l1/closed-l2/closed-l3/moved.txt".into(), to: "engineering/movable-back.txt".into() }];
    let idx = commit_event(&mut importer, "move: hidden to visible", &mut changes, &mut event_index, &mut special_commits)?;
    move_commits.push(MoveEvent { direction: "hidden-to-visible".into(), from: "closed-l1/closed-l2/closed-l3/moved.txt".into(), to: "engineering/movable-back.txt".into(), commit_index: idx });

    let mut hidden_oids = Vec::new();
    // Reuse a small deterministic payload pool. Commit count drives the long-history profile,
    // while blob count and disk usage stay bounded.
    let payload_pool = (0..if profile.reduced_content { 8 } else { 64 })
        .map(|i| marker(seed ^ i as u64, &mut rng, "history-payload"))
        .collect::<Vec<_>>();
    while special_commits < profile.total_commits {
        let n = special_commits;
        let folder = format!("facet-{:03}", (n as usize) % 500);
        let path = if n % 17 == 0 { "hidden-only/history.txt".to_string() } else { format!("{folder}/history.txt") };
        let payload = &payload_pool[(n as usize) % payload_pool.len()];
        let last_change = add_blob(&mut importer, payload, true)?;
        let mut changes = vec![Change::Set { path, mark: last_change }];
        commit_event(&mut importer, &format!("history: deterministic update {n}"), &mut changes, &mut event_index, &mut special_commits)?;
    }
    importer.finish()?;
    let commits = Command::new("git").args(["-C", repo.to_str().unwrap(), "rev-list", "--reverse", "main"]).output()?;
    let commits = String::from_utf8_lossy(&commits.stdout).lines().map(str::to_string).collect::<Vec<_>>();
    for event in &mut grant_revoke_events {
        event.commit_oid = commits.get(event.commit_index as usize).cloned().unwrap_or_default();
    }
    let list = Command::new("git").args(["-C", repo.to_str().unwrap(), "rev-list", "--objects", "--all"]).output()?;
    let text = String::from_utf8_lossy(&list.stdout);
    for line in text.lines() {
        let mut it = line.splitn(2, ' ');
        let oid = it.next().unwrap_or_default();
        let path = it.next().unwrap_or_default();
        if path.starts_with("hidden-only/") || path.starts_with("closed-l1/closed-l2/closed-l3/admin-only/") {
            if !oid.is_empty() && !hidden_oids.iter().any(|x| x == oid) { hidden_oids.push(oid.to_string()); }
        }
    }
    let manifest = Manifest {
        format: FORMAT,
        seed,
        profile: profile_name.to_string(),
        total_commits: profile.total_commits,
        persons: people.len(),
        facets: specs,
        grant_revoke_events,
        move_commits,
        reassignment_commits,
        hidden_oids,
        k_target_folders: vec!["shared-10".into(), "shared-100".into(), "shared-500".into(), "facet-000".into()],
        visible_sample_paths: vec!["engineering/README.md".into(), "shared-10/public.txt".into(), "facet-000/marker.txt".into()],
        hidden_sample_paths: vec!["closed-l1/closed-l2/closed-l3/secret.txt".into(), "hidden-only/secret.txt".into()],
        secret_markers,
    };
    let mut file = File::create(out.join("manifest.json"))?;
    serde_json::to_writer_pretty(&mut file, &manifest).map_err(io::Error::other)?;
    file.write_all(b"\n")?;
    Ok(Generated { manifest, repo })
}
