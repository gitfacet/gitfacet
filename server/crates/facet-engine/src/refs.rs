//! Protected facet references and validation.
use crate::{mapping, periods_codec, EngineError};
use gitacl_core::{Oid, Sha256};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

fn hardened_git(repo: &Path) -> Command {
    let mut command = crate::git_command();
    command
        .arg("--git-dir")
        .arg(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}
pub fn branch_ref(hash: &Sha256, branch: &str) -> String {
    format!(
        "refs/namespaces/facets/refs/namespaces/{}/refs/heads/{branch}",
        hash
    )
}
pub fn upstream_ref(hash: &Sha256, branch: &str) -> String {
    format!("refs/facets-meta/{}/upstream/{branch}", hash)
}
pub fn periods_ref(hash: &Sha256) -> String {
    format!("refs/facets-meta/{hash}/periods")
}
pub fn f2m_ref(hash: &Sha256) -> String {
    format!("refs/facets-meta/{hash}/f2m")
}
pub fn m2f_ref(hash: &Sha256) -> String {
    format!("refs/facets-meta/{hash}/m2f")
}
pub fn delete_namespace(facets_repo: &Path, hash: &Sha256) -> Result<usize, EngineError> {
    let prefix_a = format!("refs/namespaces/facets/refs/namespaces/{hash}");
    let prefix_b = format!("refs/facets-meta/{hash}");
    let out = hardened_git(facets_repo)
        .args(["for-each-ref", "--format=%(refname)", &prefix_a, &prefix_b])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !out.status.success() {
        return Err(EngineError::Internal);
    }
    let refs: BTreeSet<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if refs.is_empty() {
        return Ok(0);
    }
    let mut input = String::from("start\n");
    for name in &refs {
        input.push_str("delete ");
        input.push_str(name);
        input.push('\n');
    }
    input.push_str("prepare\ncommit\n");
    let mut child = hardened_git(facets_repo)
        .args(["update-ref", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    use std::io::Write;
    child
        .stdin
        .take()
        .ok_or(EngineError::Internal)?
        .write_all(input.as_bytes())
        .map_err(|_| EngineError::Internal)?;
    if !child.wait().map_err(|_| EngineError::Internal)?.success() {
        return Err(EngineError::ConcurrentConflict);
    }
    sync_ref_dirs(facets_repo, hash);
    Ok(refs.len())
}

/// Delete one branch from a facet namespace while retaining all other branch materializations.
pub fn prune_facet_branch(
    facets_repo: &Path,
    hash: &Sha256,
    branch: &str,
) -> Result<(), EngineError> {
    let branch_name = branch_ref(hash, branch);
    let upstream_name = upstream_ref(hash, branch);
    let mut input = String::from("start\n");
    input.push_str(&format!("delete {branch_name}\n"));
    input.push_str(&format!("delete {upstream_name}\nprepare\ncommit\n"));
    let mut child = hardened_git(facets_repo)
        .args(["update-ref", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    use std::io::Write;
    child
        .stdin
        .take()
        .ok_or(EngineError::Internal)?
        .write_all(input.as_bytes())
        .map_err(|_| EngineError::Internal)?;
    if !child.wait().map_err(|_| EngineError::Internal)?.success() {
        return Err(EngineError::ConcurrentConflict);
    }
    sync_ref_dirs(facets_repo, hash);
    Ok(())
}

fn sync_ref_dirs(facets_repo: &Path, hash: &Sha256) {
    for path in [
        facets_repo.join("refs/facets-meta").join(hash.to_string()),
        facets_repo
            .join("refs/namespaces/facets/refs/namespaces")
            .join(hash.to_string())
            .join("refs/heads"),
    ] {
        if let Ok(file) = std::fs::File::open(path) {
            let _ = file.sync_all();
        }
    }
}
pub fn ref_oid(repo: &Path, name: &str) -> Result<Option<Oid>, EngineError> {
    let out = crate::git_command()
        .arg("--git-dir")
        .arg(repo)
        .args(["rev-parse", "--verify", name])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !out.status.success() {
        return Ok(None);
    };
    Ok(Some(
        Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim())
            .map_err(|_| EngineError::CorruptMetadata)?,
    ))
}
#[allow(clippy::too_many_arguments)]
pub fn commit_facet_transaction(
    main_repo: &Path,
    facets_repo: &Path,
    hash: &Sha256,
    branch: &str,
    facet: Option<Oid>,
    upstream: Oid,
    periods: Oid,
    f2m: Oid,
    m2f: Oid,
    old_facet: Option<Oid>,
    old_upstream: Option<Oid>,
    old_periods: Option<Oid>,
    old_f2m: Option<Oid>,
    old_m2f: Option<Oid>,
) -> Result<(), EngineError> {
    let upstream_hex = upstream.to_hex();
    let check = hardened_git(main_repo)
        .args(["cat-file", "-e", &format!("{upstream_hex}^{{commit}}")])
        .status()
        .map_err(|_| EngineError::Internal)?;
    if !check.success() {
        return Err(EngineError::CorruptMetadata);
    }
    let br = branch_ref(hash, branch);
    let up = upstream_ref(hash, branch);
    let p = periods_ref(hash);
    let f = f2m_ref(hash);
    let m = m2f_ref(hash);
    let old_hex = |oid: Option<Oid>| oid.map(|v| v.to_hex()).unwrap_or_else(|| "0".repeat(40));
    let mut input = String::from("start\n");
    match facet {
        Some(new) => input.push_str(&format!(
            "update {br} {} {}\n",
            new.to_hex(),
            old_hex(old_facet)
        )),
        None if old_facet.is_some() => {
            input.push_str(&format!("delete {br} {}\n", old_hex(old_facet)))
        }
        None => {}
    }
    input.push_str(&format!(
        "update {up} {} {}\n",
        upstream.to_hex(),
        old_hex(old_upstream)
    ));
    input.push_str(&format!(
        "update {p} {} {}\n",
        periods.to_hex(),
        old_hex(old_periods)
    ));
    input.push_str(&format!(
        "update {f} {} {}\n",
        f2m.to_hex(),
        old_hex(old_f2m)
    ));
    input.push_str(&format!(
        "update {m} {} {}\n",
        m2f.to_hex(),
        old_hex(old_m2f)
    ));
    input.push_str("prepare\ncommit\n");
    for dir in [
        facets_repo.join("objects"),
        facets_repo.join("objects/info"),
        facets_repo.join("objects/pack"),
    ] {
        if let Ok(file) = std::fs::File::open(&dir) {
            let _ = file.sync_all();
        }
    }
    let mut child = hardened_git(facets_repo)
        .args(["update-ref", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    use std::io::Write;
    child
        .stdin
        .take()
        .ok_or(EngineError::Internal)?
        .write_all(input.as_bytes())
        .map_err(|_| EngineError::Internal)?;
    if !child.wait().map_err(|_| EngineError::Internal)?.success() {
        return Err(EngineError::ConcurrentConflict);
    }
    sync_ref_dirs(facets_repo, hash);
    Ok(())
}

pub fn scan_and_validate_namespaces(
    main_repo: &Path,
    facets_repo: &Path,
    max_periods: usize,
    max_rule_bytes: usize,
) -> Result<Vec<String>, EngineError> {
    let out = crate::git_command()
        .arg("--git-dir")
        .arg(facets_repo)
        .args([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/facets-meta",
            "refs/namespaces/facets/refs/namespaces",
        ])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !out.status.success() {
        return Err(EngineError::Internal);
    }
    let main_gix = gix::open(main_repo).map_err(|_| EngineError::Internal)?;
    let facets_gix = gix::open(facets_repo).map_err(|_| EngineError::Internal)?;
    let mut ref_map = std::collections::BTreeMap::new();
    let mut meta_hashes = std::collections::BTreeSet::new();
    let mut namespace_refs = Vec::new();
    let mut bad = std::collections::BTreeSet::new();

    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        let Some(oid_hex) = fields.next() else {
            return Err(EngineError::CorruptMetadata);
        };
        let oid = Oid::from_hex(oid_hex).map_err(|_| EngineError::CorruptMetadata)?;
        if let Some(hash) = name
            .strip_prefix("refs/facets-meta/")
            .and_then(|s| s.split('/').next())
        {
            meta_hashes.insert(hash.to_string());
        } else if name.starts_with("refs/namespaces/facets/refs/namespaces/") {
            namespace_refs.push(name.to_string());
        }
        ref_map.insert(name.to_string(), oid);
    }

    let mut valid_blobs = std::collections::HashSet::new();
    let mut valid_main_commits = std::collections::HashSet::new();

    for hash in &meta_hashes {
        let Ok(h) = Sha256::from_hex(hash) else {
            bad.insert(hash.clone());
            continue;
        };
        let periods_name = periods_ref(&h);
        let valid_periods = ref_map
            .get(&periods_name)
            .and_then(|id| {
                facets_gix
                    .find_blob(gix::ObjectId::from_bytes_or_panic(id.as_bytes()))
                    .ok()
            })
            .is_some_and(|blob| {
                periods_codec::decode_and_verify(&blob.data, h, max_periods, max_rule_bytes).is_ok()
            });
        if !valid_periods {
            bad.insert(hash.clone());
            continue;
        }
        for name in [f2m_ref(&h), m2f_ref(&h)] {
            match ref_map.get(&name).copied() {
                Some(root)
                    if mapping::validate_with_repo(&facets_gix, root, &mut valid_blobs).is_ok() => {
                }
                _ => {
                    bad.insert(hash.clone());
                }
            }
        }
        let prefix = format!("refs/facets-meta/{hash}/upstream/");
        for (rname, &oid) in ref_map.range(prefix.clone()..) {
            if !rname.starts_with(&prefix) {
                break;
            }
            if !valid_main_commits.contains(&oid) {
                let ok = main_gix
                    .find_commit(gix::ObjectId::from_bytes_or_panic(oid.as_bytes()))
                    .is_ok();
                if ok {
                    valid_main_commits.insert(oid);
                } else {
                    bad.insert(hash.clone());
                }
            }
        }
    }

    for rname in namespace_refs {
        let Some(rest) = rname.strip_prefix("refs/namespaces/facets/refs/namespaces/") else {
            continue;
        };
        if let Some(hash) = rest.split('/').next() {
            if !bad.contains(hash) {
                if let Ok(h) = Sha256::from_hex(hash) {
                    if !ref_map.contains_key(&periods_ref(&h)) {
                        bad.insert(hash.to_string());
                    } else if let Some(branch) = rest
                        .strip_prefix(hash)
                        .and_then(|value| value.strip_prefix("/refs/heads/"))
                    {
                        if !ref_map.contains_key(&upstream_ref(&h, branch)) {
                            bad.insert(hash.to_string());
                        }
                    }
                } else {
                    bad.insert(hash.to_string());
                }
            }
        }
    }

    let bad: Vec<String> = bad.into_iter().collect();
    for value in &bad {
        if let Ok(hash) = Sha256::from_hex(value) {
            let _ = delete_namespace(facets_repo, &hash);
        }
    }
    Ok(bad)
}
