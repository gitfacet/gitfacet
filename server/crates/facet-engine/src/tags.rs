//! Filtered Git tags (ADR-031).
//!
//! The default branch's ACL decides which tags a caller sees. A tag is visible only when its
//! peeled target is a commit reachable from a branch the caller already sees, that commit brought
//! a change the caller can see, and its facet commit is reachable from an advertised facet tip.
//! Tags therefore never make an object reachable that the visible branches do not already expose.

use crate::layout::MainRepository;
use crate::sync::{
    hardened_async, ls_refs_client, run_bounded, send_bytes_with_retry, FetchOutcome, SyncOptions,
};
use crate::{commit, mapping, read, refs, EngineError};
use gitacl_core::{valid_push_branch_name, Oid, RemoteTag, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command as TokioCommand;

/// Longest tag message served or accepted, after its signature block is removed.
pub const MAX_TAG_MESSAGE_BYTES: usize = 64 * 1024;
/// Longest tag object read: a full message plus room for headers and a signature.
pub const MAX_TAG_OBJECT_BYTES: u64 = 128 * 1024;
/// Private refs of `main.git` that keep fetched annotated tag objects alive.
const TAG_OBJECT_PREFIX: &str = "refs/gitfacet/tag-objects/";
const FETCH_BATCH: usize = 1000;
const MAX_TAG_CHAIN: usize = 16;
const SIGNATURE_STARTS: [&[u8]; 4] = [
    b"-----BEGIN PGP SIGNATURE-----",
    b"-----BEGIN PGP MESSAGE-----",
    b"-----BEGIN SSH SIGNATURE-----",
    b"-----BEGIN SIGNED MESSAGE-----",
];

fn id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}

/// Tag names follow the same rules as pushed branch names (`git check-ref-format` plus a length
/// limit and no option-like or reserved name).
pub fn valid_tag_name(name: &str) -> bool {
    valid_push_branch_name(name)
}

/// One branch the caller sees: its upstream head and the facet tip advertised for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VisibleHead {
    pub upstream: Oid,
    pub facet: Oid,
}

/// An upstream tag the caller may see, before its object is rewritten.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisibleTag {
    pub tag: RemoteTag,
    pub facet: Oid,
}

/// A tag as the caller sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedTag {
    pub name: String,
    /// Object advertised under `refs/tags/<name>`.
    pub oid: Oid,
    /// Facet commit the tag points at.
    pub target: Oid,
    /// Upstream value of the ref. Never sent to a client.
    pub upstream: Oid,
    /// Rewritten tag object, for an annotated tag.
    pub object: Option<Vec<u8>>,
    pub tagger: Option<String>,
    pub message: Option<String>,
}

impl ProjectedTag {
    pub fn annotated(&self) -> bool {
        self.object.is_some()
    }
}

/// Fields of a raw Git tag object.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagObject {
    pub object: Oid,
    pub kind: String,
    pub name: String,
    pub tagger: Option<String>,
    pub message: Vec<u8>,
}

impl TagObject {
    /// Parse the canonical header order. Unknown headers after the tagger (signature headers,
    /// for example) are ignored.
    pub fn parse(raw: &[u8]) -> Option<Self> {
        let split = raw.windows(2).position(|pair| pair == b"\n\n");
        let (headers, message) = match split {
            Some(at) => (&raw[..at], &raw[at + 2..]),
            None => (raw.strip_suffix(b"\n").unwrap_or(raw), &raw[raw.len()..]),
        };
        if headers.contains(&0) {
            return None;
        }
        let mut lines = headers.split(|byte| *byte == b'\n');
        let mut field = |name: &str| -> Option<String> {
            let line = std::str::from_utf8(lines.next()?).ok()?;
            Some(line.strip_prefix(name)?.strip_prefix(' ')?.to_string())
        };
        let object = Oid::from_hex(&field("object")?).ok()?;
        let kind = field("type")?;
        let name = field("tag")?;
        let tagger = match lines.next() {
            None => None,
            Some(line) => match line.strip_prefix(b"tagger ") {
                Some(tagger) => {
                    let tagger = std::str::from_utf8(tagger).ok()?;
                    if !valid_tagger(tagger) {
                        return None;
                    }
                    Some(tagger.to_string())
                }
                None => None,
            },
        };
        Some(Self {
            object,
            kind,
            name,
            tagger,
            message: message.to_vec(),
        })
    }

    /// The canonical tag object for `name` on commit `target`. Same input, same bytes: only the
    /// tagger line and the unsigned message are carried over, because a signature cannot survive
    /// a change of target.
    pub fn rewrite(&self, name: &str, target: Oid) -> Option<Vec<u8>> {
        let message = unsigned_message(&self.message);
        if message.len() > MAX_TAG_MESSAGE_BYTES || message.contains(&0) {
            return None;
        }
        let mut out = format!("object {}\ntype commit\ntag {name}\n", target.to_hex()).into_bytes();
        if let Some(tagger) = &self.tagger {
            out.extend_from_slice(format!("tagger {tagger}\n").as_bytes());
        }
        out.push(b'\n');
        out.extend_from_slice(message);
        Some(out)
    }

    pub fn is_signed(&self) -> bool {
        unsigned_message(&self.message).len() != self.message.len()
    }
}

/// `Name <email> <seconds> <timezone>`, the form `git fsck` requires.
fn valid_tagger(value: &str) -> bool {
    let Some((name, rest)) = value.split_once('<') else {
        return false;
    };
    let Some((email, date)) = rest.split_once("> ") else {
        return false;
    };
    let Some((seconds, zone)) = date.split_once(' ') else {
        return false;
    };
    name.ends_with(' ')
        && !name.contains('>')
        && !email.contains(['<', '>'])
        && !value.chars().any(char::is_control)
        && !seconds.is_empty()
        && seconds.bytes().all(|byte| byte.is_ascii_digit())
        && seconds.parse::<i64>().is_ok()
        && zone.len() == 5
        && zone.starts_with(['+', '-'])
        && zone[1..].bytes().all(|byte| byte.is_ascii_digit())
}

/// The message up to the first line that opens a signature block.
pub fn unsigned_message(message: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < message.len() {
        if SIGNATURE_STARTS
            .iter()
            .any(|marker| message[start..].starts_with(marker))
        {
            return &message[..start];
        }
        match message[start..].iter().position(|byte| *byte == b'\n') {
            Some(at) => start += at + 1,
            None => break,
        }
    }
    message
}

pub fn tag_object_id(body: &[u8]) -> Result<Oid, EngineError> {
    let id = gix::objs::compute_hash(gix::hash::Kind::Sha1, gix::object::Kind::Tag, body)
        .map_err(|_| EngineError::Internal)?;
    Oid::from_hex(&id.to_string()).map_err(|_| EngineError::Internal)
}

/// Commits of `candidates` that none of `heads` reaches.
fn unreachable(
    repo: &Path,
    candidates: &BTreeSet<Oid>,
    heads: impl Iterator<Item = Oid>,
) -> Result<BTreeSet<Oid>, EngineError> {
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut input = String::new();
    for candidate in candidates {
        input.push_str(&format!("{candidate}\n"));
    }
    for head in heads {
        input.push_str(&format!("^{head}\n"));
    }
    let mut child = crate::git_command()
        .arg("--git-dir")
        .arg(repo)
        .args(["rev-list", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    let mut stdin = child.stdin.take().ok_or(EngineError::Internal)?;
    // `rev-list` reads its whole input before it prints, so this cannot deadlock.
    let written = stdin.write_all(input.as_bytes());
    drop(stdin);
    let output = child
        .wait_with_output()
        .map_err(|_| EngineError::Internal)?;
    if written.is_err() || !output.status.success() {
        return Err(EngineError::Unavailable);
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| Oid::from_hex(line).ok())
        .filter(|oid| candidates.contains(oid))
        .collect())
}

/// Map each upstream commit the caller may see through a tag to its facet commit. Everything
/// else (missing objects, blobs, trees, orphan or hidden commits) is absent from the result.
pub fn visible_commits(
    main: &Path,
    facets: &Path,
    filter: &Sha256,
    heads: &[VisibleHead],
    candidates: impl IntoIterator<Item = Oid>,
) -> Result<BTreeMap<Oid, Oid>, EngineError> {
    let Some(m2f) = refs::ref_oid(facets, &refs::m2f_ref(filter))? else {
        return Ok(BTreeMap::new());
    };
    if heads.is_empty() {
        return Ok(BTreeMap::new());
    }
    let main_repo = gix::open(main).map_err(|_| EngineError::Unavailable)?;
    let facet_repo = gix::open(facets).map_err(|_| EngineError::Unavailable)?;
    let mut commits: BTreeSet<Oid> = candidates
        .into_iter()
        .filter(|oid| {
            main_repo
                .find_header(id(*oid))
                .is_ok_and(|header| header.kind() == gix::object::Kind::Commit)
        })
        .collect();
    let orphans = unreachable(main, &commits, heads.iter().map(|head| head.upstream))?;
    commits.retain(|oid| !orphans.contains(oid));

    let mut visible = BTreeMap::new();
    for upstream in commits {
        let Some(facet) = mapping::lookup_in(&facet_repo, m2f, upstream)? else {
            continue;
        };
        // A commit whose changes are all hidden inherits the facet commit of its first parent.
        // Showing its tag would reveal that the hidden commit exists.
        if let Some(parent) = commit::commit_parents(&main_repo, upstream)?.first() {
            if mapping::lookup_in(&facet_repo, m2f, *parent)? == Some(facet) {
                continue;
            }
        }
        if facet_repo
            .find_header(id(facet))
            .is_ok_and(|header| header.kind() == gix::object::Kind::Commit)
            && read::has_root_entries_in(&facet_repo, facet)?
        {
            visible.insert(upstream, facet);
        }
    }
    // Past permission periods can cut a facet's history. Never point outside what is advertised.
    let facet_commits: BTreeSet<Oid> = visible.values().copied().collect();
    let cut = unreachable(facets, &facet_commits, heads.iter().map(|head| head.facet))?;
    visible.retain(|_, facet| !cut.contains(facet));
    Ok(visible)
}

/// Upstream commit that produced facet commit `facet`. Commits whose changes are all hidden share
/// the facet commit of their first parent, so walk back to the one that is not inherited.
pub fn source_commit(
    main: &Path,
    facets: &Path,
    filter: &Sha256,
    facet: Oid,
) -> Result<Option<Oid>, EngineError> {
    let (Some(f2m), Some(m2f)) = (
        refs::ref_oid(facets, &refs::f2m_ref(filter))?,
        refs::ref_oid(facets, &refs::m2f_ref(filter))?,
    ) else {
        return Ok(None);
    };
    let main_repo = gix::open(main).map_err(|_| EngineError::Unavailable)?;
    let facet_repo = gix::open(facets).map_err(|_| EngineError::Unavailable)?;
    let Some(mut upstream) = mapping::lookup_f2m(facets, f2m, facet)? else {
        return Ok(None);
    };
    while let Some(parent) = commit::commit_parents(&main_repo, upstream)?.first() {
        if mapping::lookup_in(&facet_repo, m2f, *parent)? != Some(facet) {
            break;
        }
        upstream = *parent;
    }
    Ok(Some(upstream))
}

/// Paths `commit` changes on every parent edge, including reverted sides of a merge.
pub fn touched_paths(main: &Path, commit: Oid) -> Result<BTreeSet<String>, EngineError> {
    let output = crate::git_command()
        .arg("--git-dir")
        .arg(main)
        .args([
            "diff-tree",
            "-r",
            "-m",
            "-z",
            "--root",
            "--no-commit-id",
            "--no-renames",
            "--name-only",
        ])
        .arg(commit.to_hex())
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !output.status.success() {
        return Err(EngineError::Unavailable);
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

/// Keep the tags whose target commit the caller may see.
pub fn visible_tags(
    main: &Path,
    facets: &Path,
    filter: &Sha256,
    heads: &[VisibleHead],
    tags: Vec<RemoteTag>,
) -> Result<Vec<VisibleTag>, EngineError> {
    let commits = visible_commits(
        main,
        facets,
        filter,
        heads,
        tags.iter()
            .filter(|tag| valid_tag_name(&tag.name))
            .map(RemoteTag::target),
    )?;
    Ok(tags
        .into_iter()
        .filter(|tag| valid_tag_name(&tag.name))
        .filter_map(|tag| {
            let facet = *commits.get(&tag.target())?;
            Some(VisibleTag { tag, facet })
        })
        .collect())
}

/// Annotated tag objects of `tags` that `main.git` does not hold yet.
pub fn missing_tag_objects(main: &Path, tags: &[VisibleTag]) -> Result<Vec<Oid>, EngineError> {
    let repo = gix::open(main).map_err(|_| EngineError::Unavailable)?;
    let mut missing: Vec<Oid> = tags
        .iter()
        .filter(|visible| visible.tag.peeled.is_some())
        .map(|visible| visible.tag.oid)
        .filter(|oid| repo.find_header(id(*oid)).is_err())
        .collect();
    missing.sort();
    missing.dedup();
    Ok(missing)
}

fn read_tag(repo: &gix::Repository, oid: Oid) -> Option<TagObject> {
    let header = repo.find_header(id(oid)).ok()?;
    if header.kind() != gix::object::Kind::Tag || header.size() > MAX_TAG_OBJECT_BYTES {
        return None;
    }
    TagObject::parse(&repo.find_object(id(oid)).ok()?.data)
}

/// Whether the tag object chain really ends at the commit the listing announced.
fn peels_to(repo: &gix::Repository, first: &TagObject, target: Oid) -> bool {
    let mut current = first.clone();
    for _ in 0..MAX_TAG_CHAIN {
        match current.kind.as_str() {
            "commit" => return current.object == target,
            "tag" => match read_tag(repo, current.object) {
                Some(next) => current = next,
                None => return false,
            },
            _ => return false,
        }
    }
    false
}

/// Rewrite visible tags for the caller. A tag whose object is missing, malformed, or too large is
/// left out.
pub fn project_tags(
    main: &Path,
    visible: Vec<VisibleTag>,
) -> Result<Vec<ProjectedTag>, EngineError> {
    let repo = gix::open(main).map_err(|_| EngineError::Unavailable)?;
    let mut out = Vec::with_capacity(visible.len());
    for VisibleTag { tag, facet } in visible {
        if tag.peeled.is_none() {
            out.push(ProjectedTag {
                name: tag.name,
                oid: facet,
                target: facet,
                upstream: tag.oid,
                object: None,
                tagger: None,
                message: None,
            });
            continue;
        }
        let Some(source) = read_tag(&repo, tag.oid) else {
            continue;
        };
        if !peels_to(&repo, &source, tag.target()) {
            continue;
        }
        let Some(body) = source.rewrite(&tag.name, facet) else {
            continue;
        };
        out.push(ProjectedTag {
            oid: tag_object_id(&body)?,
            target: facet,
            upstream: tag.oid,
            object: Some(body),
            tagger: source.tagger,
            message: Some(String::from_utf8_lossy(unsigned_message(&source.message)).into_owned()),
            name: tag.name,
        });
    }
    Ok(out)
}

/// Write rewritten tag objects into a private staging repository.
pub fn write_tag_objects<'a>(
    repo: &Path,
    bodies: impl IntoIterator<Item = &'a [u8]>,
) -> Result<(), EngineError> {
    let repo = gix::open(repo).map_err(|_| EngineError::Unavailable)?;
    use gix::prelude::Write as _;
    for body in bodies {
        repo.write_buf(gix::object::Kind::Tag, body)
            .map_err(|_| EngineError::Internal)?;
    }
    Ok(())
}

/// Read `refs/tags/*` from packet lines. Accepts protocol v2 (`peeled:<oid>` attributes) and v0
/// (a separate `<ref>^{}` line).
fn parse_packet_lines(bytes: &[u8]) -> Result<Vec<RemoteTag>, EngineError> {
    let mut lines = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let length = bytes
            .get(at..at + 4)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| usize::from_str_radix(hex, 16).ok())
            .ok_or(EngineError::CorruptMetadata)?;
        at += 4;
        if length < 4 {
            continue;
        }
        let line = bytes
            .get(at..at + length - 4)
            .ok_or(EngineError::CorruptMetadata)?;
        at += length - 4;
        lines.push(line.split(|byte| *byte == 0).next().unwrap_or(line));
    }
    parse_ref_lines(lines.into_iter())
}

fn parse_ref_lines<'a>(
    lines: impl Iterator<Item = &'a [u8]>,
) -> Result<Vec<RemoteTag>, EngineError> {
    let mut tags = BTreeMap::<String, RemoteTag>::new();
    for line in lines {
        // A name that is not UTF-8 cannot be a valid tag here.
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut fields = line.split_ascii_whitespace();
        let (Some(oid), Some(name)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        let oid = Oid::from_hex(oid).map_err(|_| EngineError::CorruptMetadata)?;
        if let Some(name) = name.strip_suffix("^{}") {
            if let Some(tag) = tags.get_mut(name) {
                tag.peeled = Some(oid);
            }
            continue;
        }
        let peeled = fields
            .find_map(|field| field.strip_prefix("peeled:"))
            .map(Oid::from_hex)
            .transpose()
            .map_err(|_| EngineError::CorruptMetadata)?;
        tags.insert(
            name.to_string(),
            RemoteTag {
                name: name.to_string(),
                oid,
                peeled,
            },
        );
    }
    Ok(tags.into_values().collect())
}

/// List the upstream tags, with the commit each annotated tag peels to, without fetching objects.
pub async fn list_remote(remote: &str, opts: &SyncOptions) -> Result<Vec<RemoteTag>, EngineError> {
    if remote.starts_with("file://") {
        let mut command = TokioCommand::new("git");
        command.args(["ls-remote", "--tags", remote]);
        hardened_async(&mut command, opts);
        let output = run_bounded(command, opts.timeout).await?.stdout;
        return parse_ref_lines(output.split(|byte| *byte == b'\n'));
    }
    let client = ls_refs_client()?;
    let base = remote.trim_end_matches('/');
    let authorized = |mut request: reqwest::RequestBuilder| {
        request = request.timeout(opts.timeout);
        match &opts.authorization {
            Some(value) => request.header("Authorization", value),
            None => request,
        }
    };
    // Same rule as the branch listing: local servers often speak only protocol v0.
    if !remote.contains("127.0.0.1") && !remote.contains("localhost") {
        const BODY: &str = "0014command=ls-refs\n00010009peel\n001aref-prefix refs/tags/\n0000";
        let answer = send_bytes_with_retry(
            || {
                authorized(client.post(format!("{base}/git-upload-pack")))
                    .header("Git-Protocol", "version=2")
                    .header("Content-Type", "application/x-git-upload-pack-request")
                    .body(BODY)
            },
            true,
        )
        .await?;
        if let FetchOutcome::Ok(bytes) = answer {
            if bytes.ends_with(b"0000") {
                if let Ok(tags) = parse_packet_lines(&bytes) {
                    return Ok(tags);
                }
            }
        }
    }
    let answer = send_bytes_with_retry(
        || authorized(client.get(format!("{base}/info/refs?service=git-upload-pack"))),
        false,
    )
    .await?;
    match answer {
        FetchOutcome::Ok(bytes) if bytes.ends_with(b"0000") => parse_packet_lines(&bytes),
        FetchOutcome::Ok(_) => Err(EngineError::CorruptMetadata),
        FetchOutcome::NonSuccess => Err(EngineError::Unavailable),
    }
}

/// Fetch annotated tag objects by id into private refs, and drop the ones no longer listed.
pub async fn fetch_tag_objects(
    repo: &MainRepository,
    remote: &str,
    opts: &SyncOptions,
    wanted: &[Oid],
    listed: &BTreeSet<Oid>,
) -> Result<(), EngineError> {
    let _lock = repo.fetch_lock.lock().await;
    for batch in wanted.chunks(FETCH_BATCH) {
        let mut fetch = TokioCommand::new("git");
        fetch.arg("--git-dir").arg(repo.path()).args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            remote,
        ]);
        for oid in batch {
            fetch.arg(format!("+{oid}:{TAG_OBJECT_PREFIX}{oid}"));
        }
        hardened_async(&mut fetch, opts);
        run_bounded(fetch, opts.timeout).await?;
    }
    let path = repo.path().to_path_buf();
    let listed = listed.clone();
    tokio::task::spawn_blocking(move || prune_tag_objects(&path, &listed))
        .await
        .map_err(|_| EngineError::Internal)?
}

fn prune_tag_objects(repo: &Path, listed: &BTreeSet<Oid>) -> Result<(), EngineError> {
    let output = crate::git_command()
        .arg("--git-dir")
        .arg(repo)
        .args(["for-each-ref", "--format=%(refname)", TAG_OBJECT_PREFIX])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !output.status.success() {
        return Err(EngineError::Unavailable);
    }
    let stale: String = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|name| {
            name.strip_prefix(TAG_OBJECT_PREFIX)
                .and_then(|oid| Oid::from_hex(oid).ok())
                .is_none_or(|oid| !listed.contains(&oid))
        })
        .map(|name| format!("delete {name}\n"))
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    let mut child = crate::git_command()
        .arg("--git-dir")
        .arg(repo)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| EngineError::Internal)?;
    let written = child
        .stdin
        .take()
        .ok_or(EngineError::Internal)?
        .write_all(stale.as_bytes());
    let status = child.wait().map_err(|_| EngineError::Internal)?;
    if written.is_err() || !status.success() {
        return Err(EngineError::Unavailable);
    }
    Ok(())
}
