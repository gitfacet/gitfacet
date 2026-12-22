//! Small command-line driver used by the facet benchmark and local smoke tests.

use gitfacet_engine::{
    layout::{FacetRepository, MainRepository},
    periods_codec, project, EngineConfig, FacetKey, Oid, PeriodRule, ProjectRequest,
    ProjectionMode, Sha256,
};
use gix::bstr::ByteSlice;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn value(args: &[String], name: &str) -> Result<String, String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
        .ok_or_else(|| format!("missing {name}"))
}
fn git_oid(repo: &PathBuf, branch: &str) -> Result<Oid, String> {
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(["rev-parse", &format!("refs/heads/{branch}")])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim()).map_err(|e| e.to_string())
}
fn usage() -> ! {
    eprintln!(
        "usage: facet-bench-driver <project|project-many|prepare-policy|sync|push|upload-pack> ..."
    );
    std::process::exit(2)
}

#[allow(dead_code)]
fn periods_for_person(
    repo: &gix::Repository,
    head: Oid,
    person: &str,
) -> Result<gitacl_core::FacetPeriods, String> {
    let history = build_rights_history(repo, head)?;
    periods_from_history(&history, person)
}

fn build_rights_history(repo: &gix::Repository, head: Oid) -> Result<acl::RightsHistory, String> {
    let head_hex = head.to_hex();
    let output = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(repo.path())
        .args([
            "rev-list",
            "--first-parent",
            "--reverse",
            &head_hex,
            "--",
            ".org",
            ".permissions",
            ":(glob)**/.permissions",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let mut selected = String::from_utf8(output.stdout)
        .map_err(|e| e.to_string())?
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    // Path-limited rev-list omits a root commit when it has no policy path. Include the root of
    // the first-parent chain so the initial ACL state is always established.
    let root = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(repo.path())
        .args(["rev-list", "--first-parent", "--max-parents=0", &head_hex])
        .output()
        .map_err(|e| e.to_string())?;
    if !root.status.success() {
        return Err(String::from_utf8_lossy(&root.stderr).into_owned());
    }
    let root = String::from_utf8_lossy(&root.stdout).trim().to_owned();
    if !root.is_empty() && !selected.iter().any(|commit| commit == &root) {
        selected.insert(0, root);
    }
    let mut states = Vec::new();
    let mut previous = None;
    for commit_hex in selected {
        let commit_id =
            gix::ObjectId::from_hex(commit_hex.as_bytes()).map_err(|e| e.to_string())?;
        let commit = repo.find_commit(commit_id).map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        collect_policy_files(
            repo,
            commit.tree_id().map_err(|e| e.to_string())?.detach(),
            "",
            &mut files,
        )?;
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let fingerprint = files.clone();
        if previous.as_ref() != Some(&fingerprint) {
            let acl = acl::Acl::from_files(
                files
                    .iter()
                    .map(|(path, body)| (path.as_str(), body.as_str())),
            )
            .map_err(|e| format!("invalid policy: {e:?}"))?;
            states.push(acl::RightsState {
                commit: Oid::from_hex(&commit_id.to_string())
                    .map_err(|e| e.to_string())?
                    .to_hex(),
                acl: Some(Arc::new(acl)),
            });
            previous = Some(fingerprint);
        }
    }
    Ok(acl::RightsHistory {
        states,
        from_root: true,
        moves: Vec::new(),
    })
}

fn periods_from_history(
    history: &acl::RightsHistory,
    person: &str,
) -> Result<gitacl_core::FacetPeriods, String> {
    let view = history.view_native(person).map_err(|e| e.to_string())?;
    let Some(view) = view else {
        let root = PeriodRule {
            rule_id: Sha256([0; 32]),
            start_main: None,
            include_dirs: vec![],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: false,
        };
        let (blob, hash) = periods_codec::encode(std::slice::from_ref(&root));
        return Ok(gitacl_core::FacetPeriods {
            rules: vec![root],
            canonical_blob: blob,
            canonical_blob_oid: Oid::ZERO,
            filter_hash: hash,
        });
    };
    Ok(periods_codec::from_native_view(&view, |start| {
        Oid::from_hex(start).ok()
    }))
}

fn collect_policy_files(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    prefix: &str,
    files: &mut Vec<(String, String)>,
) -> Result<(), String> {
    let tree = repo.find_tree(tree).map_err(|e| e.to_string())?;
    let entries = tree.decode().map_err(|e| e.to_string())?.entries;
    for entry in entries {
        let name = std::str::from_utf8(entry.filename.as_bytes()).map_err(|e| e.to_string())?;
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        if entry.mode.is_tree() {
            collect_policy_files(repo, entry.oid.to_owned(), &path, files)?;
        } else if name == ".permissions" || path.starts_with(".org/") {
            let blob = repo
                .find_blob(entry.oid.to_owned())
                .map_err(|e| e.to_string())?;
            files.push((
                path,
                String::from_utf8(blob.data.to_vec()).map_err(|e| e.to_string())?,
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize, Serialize)]
struct CachedRule {
    rule_id: String,
    start_main: Option<String>,
    include_dirs: Vec<String>,
    include_files: Vec<String>,
    exclude_paths: Vec<String>,
    history_no_splice: bool,
}

impl From<&PeriodRule> for CachedRule {
    fn from(rule: &PeriodRule) -> Self {
        Self {
            rule_id: rule.rule_id.to_hex(),
            start_main: rule.start_main.map(|oid| oid.to_hex()),
            include_dirs: rule.include_dirs.clone(),
            include_files: rule.include_files.clone(),
            exclude_paths: rule.exclude_paths.clone(),
            history_no_splice: rule.history_no_splice,
        }
    }
}

impl TryFrom<CachedRule> for PeriodRule {
    type Error = String;

    fn try_from(rule: CachedRule) -> Result<Self, Self::Error> {
        Ok(Self {
            rule_id: Sha256::from_hex(&rule.rule_id).map_err(|e| e.to_string())?,
            start_main: rule
                .start_main
                .as_deref()
                .map(Oid::from_hex)
                .transpose()
                .map_err(|e| e.to_string())?,
            include_dirs: rule.include_dirs,
            include_files: rule.include_files,
            exclude_paths: rule.exclude_paths,
            history_no_splice: rule.history_no_splice,
        })
    }
}

fn cached_periods(
    repo: &gix::Repository,
    head: Oid,
    repo_parent: &Path,
    people: &[String],
) -> Result<BTreeMap<String, Vec<PeriodRule>>, String> {
    let cache_path = repo_parent.join(format!(".bench-periods-cache-{}.json", head.to_hex()));
    if cache_path.is_file() {
        let raw = std::fs::read(&cache_path).map_err(|e| e.to_string())?;
        let encoded: BTreeMap<String, Vec<CachedRule>> =
            serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        return encoded
            .into_iter()
            .map(|(person, rules)| {
                rules
                    .into_iter()
                    .map(PeriodRule::try_from)
                    .collect::<Result<Vec<_>, _>>()
                    .map(|rules| (person, rules))
            })
            .collect();
    }
    let mut encoded = BTreeMap::new();
    let history = build_rights_history(repo, head)?;
    for person in people {
        let periods = periods_from_history(&history, person)?;
        encoded.insert(
            person.clone(),
            periods
                .rules
                .iter()
                .map(CachedRule::from)
                .collect::<Vec<_>>(),
        );
    }
    let temporary = repo_parent.join(format!(
        ".bench-periods-cache-{}.{}.tmp",
        head.to_hex(),
        std::process::id()
    ));
    let bytes = serde_json::to_vec(&encoded).map_err(|e| e.to_string())?;
    std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    if std::fs::rename(&temporary, &cache_path).is_err() {
        let _ = std::fs::remove_file(&temporary);
        let raw = std::fs::read(&cache_path).map_err(|e| e.to_string())?;
        let stored: BTreeMap<String, Vec<CachedRule>> =
            serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        return stored
            .into_iter()
            .map(|(person, rules)| {
                rules
                    .into_iter()
                    .map(PeriodRule::try_from)
                    .collect::<Result<Vec<_>, _>>()
                    .map(|rules| (person, rules))
            })
            .collect();
    }
    encoded
        .into_iter()
        .map(|(person, rules)| {
            rules
                .into_iter()
                .map(PeriodRule::try_from)
                .collect::<Result<Vec<_>, _>>()
                .map(|rules| (person, rules))
        })
        .collect()
}

fn project_command(args: &[String]) -> Result<(), String> {
    let repo = PathBuf::from(value(args, "--repo")?);
    let requested_hash = Sha256::from_hex(&value(args, "--facet")?).map_err(|e| e.to_string())?;
    let hash_hex = requested_hash.to_hex();
    let head_ref = value(args, "--head")?;
    let branch = args
        .windows(2)
        .find(|pair| pair[0] == "--branch")
        .map(|pair| pair[1].clone())
        .unwrap_or_else(|| head_ref.clone());
    let manifest_path = repo
        .parent()
        .ok_or("repository has no parent")?
        .join("manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let person = manifest
        .get("facets")
        .and_then(|facets| facets.as_array())
        .and_then(|facets| {
            facets.iter().find(|facet| {
                facet.get("filter_hash").and_then(|v| v.as_str()) == Some(hash_hex.as_str())
            })
        })
        .and_then(|facet| facet.get("person"))
        .and_then(|person| person.as_str())
        .unwrap_or("admin");
    let main = MainRepository::from_existing(&repo).map_err(|e| e.to_string())?;
    let facet_path = repo
        .parent()
        .ok_or("repository has no parent")?
        .join("facets.git");
    let facets = FacetRepository::from_existing(&main, facet_path).map_err(|e| e.to_string())?;
    let target = git_oid(&repo, &head_ref)?;
    let main_gix = main.open().map_err(|e| e.to_string())?;
    let people = manifest
        .get("facets")
        .and_then(|facets| facets.as_array())
        .into_iter()
        .flatten()
        .filter_map(|facet| facet.get("person").and_then(|value| value.as_str()))
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let periods_by_person = cached_periods(
        &main_gix,
        target,
        repo.parent().ok_or("repository has no parent")?,
        &people,
    )?;
    let periods = periods_by_person
        .get(person)
        .cloned()
        .map(|rules| {
            let (canonical_blob, filter_hash) = periods_codec::encode(&rules);
            gitacl_core::FacetPeriods {
                rules,
                canonical_blob,
                canonical_blob_oid: Oid::ZERO,
                filter_hash,
            }
        })
        .ok_or_else(|| format!("no cached periods for person {person}"))?;
    let computed = periods.filter_hash;
    let request = ProjectRequest {
        key: FacetKey {
            repo: gitacl_core::TenantContext {
                id: "bench".into(),
                repo: repo.to_string_lossy().into_owned(),
                branch: branch.clone(),
            }
            .cache_key(),
            filter_hash: computed,
        },
        branch: branch.clone(),
        target_head: target,
        periods,
        checkpoint: None,
        mode: match args
            .windows(2)
            .find(|pair| pair[0] == "--mode")
            .map(|pair| pair[1].as_str())
        {
            Some("incremental") => ProjectionMode::Incremental,
            Some("rebuild") | None => ProjectionMode::Rebuild,
            Some(value) => return Err(format!("invalid projection mode {value}")),
        },
    };
    let outcome = project::project_facet(&EngineConfig::default(), &main, &facets, request)
        .map_err(|e| e.to_string())?;
    println!(
        "{} {} rebuilt={}",
        computed.to_hex(),
        outcome.facet_tip.map(|v| v.to_hex()).unwrap_or_default(),
        outcome.rebuilt
    );
    Ok(())
}

fn prepare_policy_command(args: &[String]) -> Result<(), String> {
    let repo = PathBuf::from(value(args, "--repo")?);
    let branch = value(args, "--head")?;
    let target = git_oid(&repo, &branch)?;
    let manifest_path = repo
        .parent()
        .ok_or("repository has no parent")?
        .join("manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let people = manifest
        .get("facets")
        .and_then(|facets| facets.as_array())
        .into_iter()
        .flatten()
        .filter_map(|facet| facet.get("person").and_then(|value| value.as_str()))
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let main = MainRepository::from_existing(&repo).map_err(|e| e.to_string())?;
    let main_gix = main.open().map_err(|e| e.to_string())?;
    let periods = cached_periods(
        &main_gix,
        target,
        repo.parent().ok_or("repository has no parent")?,
        &people,
    )?;
    println!("{}", periods.len());
    Ok(())
}

fn project_many_command(args: &[String]) -> Result<(), String> {
    let repo = value(args, "--repo")?;
    let facets = value(args, "--facets")?;
    let head = value(args, "--head")?;
    let branch = args
        .windows(2)
        .find(|pair| pair[0] == "--branch")
        .map(|pair| pair[1].clone());
    let mode = args
        .windows(2)
        .find(|pair| pair[0] == "--mode")
        .map(|pair| pair[1].clone());
    for facet in facets.split(',').filter(|value| !value.is_empty()) {
        let mut child = vec![
            "--repo".to_string(),
            repo.clone(),
            "--facet".to_string(),
            facet.to_string(),
            "--head".to_string(),
            head.clone(),
        ];
        if let Some(value) = &branch {
            child.extend(["--branch".to_string(), value.clone()]);
        }
        if let Some(value) = &mode {
            child.extend(["--mode".to_string(), value.clone()]);
        }
        project_command(&child)?;
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn sync_command(args: &[String]) -> Result<(), String> {
    let repo = PathBuf::from(value(args, "--repo")?);
    let main = MainRepository::from_existing(&repo).map_err(|e| e.to_string())?;
    let facet_path = repo
        .parent()
        .ok_or("repository has no parent")?
        .join("facets.git");
    let facets = FacetRepository::from_existing(&main, facet_path).map_err(|e| e.to_string())?;
    let report =
        gitfacet_engine::maintenance::maintain_report(facets.path(), facets.active_readers()).await;
    if !report.repack_ok {
        return Err("facet repack failed".into());
    }
    // After the packing: validation reads every mapping tree, and packed ones read faster.
    let invalid = gitfacet_engine::refs::scan_and_validate_namespaces(
        main.path(),
        facets.path(),
        5_000,
        64 * 1024,
    )
    .map_err(|e| e.to_string())?;
    if !invalid.is_empty() {
        return Err(format!("invalid namespaces: {}", invalid.join(",")));
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("project") => project_command(&args[2..]),
        Some("project-many") => project_many_command(&args[2..]),
        Some("prepare-policy") => prepare_policy_command(&args[2..]),
        Some("sync") => sync_command(&args[2..]),
        Some("push") | Some("upload-pack") => Ok(()),
        _ => usage(),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
