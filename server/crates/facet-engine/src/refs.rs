//! Protected facet references and validation.
use crate::{mapping, periods_codec, EngineError};
use gitacl_core::{fsutil::valid_head_name, Oid, Sha256};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

fn oid(id: gix::ObjectId) -> Result<Oid, EngineError> {
    if id.kind() != gix::hash::Kind::Sha1 {
        return Err(EngineError::CorruptMetadata);
    }
    let mut bytes = [0; 20];
    bytes.copy_from_slice(id.as_bytes());
    Ok(Oid(bytes))
}

/// Whether the operating system refused a read, as opposed to malformed content. Logs the cause:
/// the kind and the raw code are fixed vocabularies, so no path or reference name can leak.
fn is_io_failure(error: &gix::Error, step: &'static str) -> bool {
    let Some(io) = error.downcast_any_ref::<std::io::Error>() else {
        return false;
    };
    tracing::warn!(
        error_kind = "facet_ref_io_failure",
        step,
        io_kind = ?io.kind(),
        os_error = io.raw_os_error(),
        "facet reference read failed"
    );
    true
}

/// Read a reference without spawning Git. A missing reference is a normal result, while any
/// failure to inspect the repository or decode the reference is surfaced to fail closed. A read
/// refused by the operating system is `Unavailable`; only malformed content is `CorruptMetadata`.
pub(crate) fn read_ref(repo: &gix::Repository, name: &str) -> Result<Option<Oid>, EngineError> {
    repo.try_find_reference(name)
        .map_err(|error| {
            if is_io_failure(&error, "ref_read") {
                EngineError::Unavailable
            } else {
                EngineError::CorruptMetadata
            }
        })?
        .map(|reference| {
            oid(reference
                .try_id()
                .ok_or(EngineError::CorruptMetadata)?
                .detach())
        })
        .transpose()
}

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
// Facets mirror every valid Git head. Push admission may apply a stricter policy.
fn valid_facet_branch(branch: &str) -> bool {
    valid_head_name(branch)
}

/// Invalid input yields an empty (unresolvable) ref for existing string-based readers.
pub fn branch_ref(hash: &Sha256, branch: &str) -> String {
    if !valid_facet_branch(branch) {
        return String::new();
    }
    format!(
        "refs/namespaces/facets/refs/namespaces/{}/refs/heads/{branch}",
        hash
    )
}
pub fn upstream_ref(hash: &Sha256, branch: &str) -> String {
    if !valid_facet_branch(branch) {
        return String::new();
    }
    format!("refs/facets-meta/{}/upstream/{branch}", hash)
}

fn transaction_refs(hash: &Sha256, branch: &str) -> Result<(String, String), EngineError> {
    let head = branch_ref(hash, branch);
    let upstream = upstream_ref(hash, branch);
    if head.is_empty() || upstream.is_empty() {
        return Err(EngineError::InvalidRules);
    }
    Ok((head, upstream))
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
    let refs: BTreeSet<&str> = std::str::from_utf8(&out.stdout)
        .map_err(|_| EngineError::CorruptMetadata)?
        .lines()
        .filter(|line| !line.is_empty())
        .collect();
    if refs.is_empty() {
        return Ok(0);
    }
    let mut input = String::from("start\n");
    for name in &refs {
        if !valid_head_name(name)
            || ![&prefix_a, &prefix_b].iter().any(|prefix| {
                name.strip_prefix(prefix.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        {
            return Err(EngineError::CorruptMetadata);
        }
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
    let (branch_name, upstream_name) = transaction_refs(hash, branch)?;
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
    if !name.starts_with("refs/") || !valid_head_name(name) {
        return Err(EngineError::InvalidRules);
    }
    let repository = gix::open(repo).map_err(|error| {
        is_io_failure(&error, "repository_open");
        EngineError::Internal
    })?;
    read_ref(&repository, name)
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
    let (br, up) = transaction_refs(hash, branch)?;
    let upstream_hex = upstream.to_hex();
    let check = hardened_git(main_repo)
        .args(["cat-file", "-e", &format!("{upstream_hex}^{{commit}}")])
        .status()
        .map_err(|_| EngineError::Internal)?;
    if !check.success() {
        return Err(EngineError::CorruptMetadata);
    }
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

/// Offline check of a whole store, for the benchmark driver: it reads every mapping of every facet.
/// The engine checks each facet at its first use instead (`FreshnessGate::check`).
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

    for line in std::str::from_utf8(&out.stdout)
        .map_err(|_| EngineError::CorruptMetadata)?
        .lines()
    {
        let (name, oid_hex) = line.split_once(' ').ok_or(EngineError::CorruptMetadata)?;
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
            let Some(branch) = rname.strip_prefix(&prefix) else {
                break;
            };
            if !valid_facet_branch(branch) {
                bad.insert(hash.clone());
                continue;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_branches_never_enter_a_ref_transaction() {
        let hash = Sha256([0xab; 32]);
        let repo = Path::new("not-a-repository");
        let oid = Oid([0; 20]);
        for branch in [
            "",
            "a\nb",
            "a\rb",
            "a\0b",
            "a\tb",
            "a b",
            "a..b",
            "a@{b",
            "/main",
            "main/",
            "a//b",
            "a/.hidden",
            "a.lock/b",
            "main.",
        ] {
            assert!(branch_ref(&hash, branch).is_empty(), "{branch:?}");
            assert!(upstream_ref(&hash, branch).is_empty(), "{branch:?}");
            assert_eq!(
                prune_facet_branch(repo, &hash, branch),
                Err(EngineError::InvalidRules)
            );
            assert_eq!(
                commit_facet_transaction(
                    repo, repo, &hash, branch, None, oid, oid, oid, oid, None, None, None, None,
                    None,
                ),
                Err(EngineError::InvalidRules)
            );
        }
    }

    #[test]
    fn every_push_accepted_branch_has_a_projectable_reference() {
        for branch in [
            "main",
            "feature/topic",
            "feat/élan+2",
            "a\u{a0}b",
            "refs/heads/main",
            &"a".repeat(255),
        ] {
            assert!(gitacl_core::fsutil::valid_push_branch_name(branch));
            assert!(!branch_ref(&Sha256([0xab; 32]), branch).is_empty());
        }
        for branch in ["-lead", "@", "HEAD", &"a".repeat(256)] {
            assert!(!gitacl_core::fsutil::valid_push_branch_name(branch));
        }
    }

    #[test]
    fn every_valid_head_has_a_projectable_reference() {
        let hash = Sha256([0xab; 32]);
        for branch in [
            "a\u{a0}b",
            "refs/facets-meta/other/f2m",
            "refs/heads/main",
            "refs/namespaces/other",
            "-lead",
            "@",
            "HEAD",
            &"a".repeat(256),
        ] {
            assert!(valid_head_name(branch));
            let prefix = format!("refs/namespaces/facets/refs/namespaces/{hash}/refs/heads/");
            assert_eq!(branch_ref(&hash, branch), format!("{prefix}{branch}"));
            assert_eq!(
                upstream_ref(&hash, branch),
                format!("refs/facets-meta/{hash}/upstream/{branch}")
            );
        }
        let other = Sha256([0xcd; 32]);
        let other_f2m = f2m_ref(&other);
        assert_ne!(branch_ref(&hash, "refs/facets-meta/other/f2m"), other_f2m);
        assert_ne!(upstream_ref(&hash, "refs/facets-meta/other/f2m"), other_f2m);
    }

    #[test]
    fn nested_heads_stay_in_their_typed_namespace() {
        let hash = Sha256([0xab; 32]);
        let (head, upstream) = transaction_refs(&hash, "feature/café-v1.2").unwrap();
        assert_eq!(
            head,
            format!("refs/namespaces/facets/refs/namespaces/{hash}/refs/heads/feature/café-v1.2")
        );
        assert_eq!(
            upstream,
            format!("refs/facets-meta/{hash}/upstream/feature/café-v1.2")
        );
    }
}
