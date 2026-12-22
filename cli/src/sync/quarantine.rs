//! Inspect pinned work without trusting ref names or recovery commands from disk.
use super::*;
use serde::Deserialize;
use serde_json::json;

#[derive(clap::Subcommand)]
pub enum QuarantineCommand {
    /// List verified quarantines.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Inspect quarantined commits by ID, ID prefix or branch name.
    Show {
        target: String,
        #[arg(long, conflicts_with = "json")]
        patch: bool,
        #[arg(long)]
        json: bool,
    },
    /// Release quarantine pins and pause markers without deleting user branches.
    Drop {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        target: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Deserialize)]
struct Manifest {
    branch: Option<String>,
    old_remote: String,
    new_remote: String,
    head: String,
    commits: Vec<String>,
    blocked_positions: Vec<usize>,
    reason: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Record {
    pub id: String,
    short_id: String,
    pub branch: Option<String>,
    pub reason: Option<String>,
    reason_summary: String,
    old_remote: String,
    new_remote: String,
    head: String,
    quarantine_ref: String,
    blocked_positions: Vec<usize>,
    #[serde(skip)]
    pub commits: Vec<String>,
}

fn describe(reason: &str) -> &str {
    match reason {
        "replay_not_eligible" => "commit is not eligible for automatic replay",
        "unavailable_path" => "commit touched a path no longer in your view",
        "new_path" => "commit created a new file (requires manual review)",
        "replay_conflict" => "merge conflict against updated remote",
        "unsupported_local_history" => "contains a merge commit or non-linear history",
        "unsupported_change" => "contains an unsupported file type or policy edit",
        "already_published" => "commit appears already published upstream",
        "unknown_ancestry" => "local branch has no proven fork on the old remote line",
        "unverified_replay" => "replayed result did not match original patch",
        other => other,
    }
}

impl Record {
    pub fn name(&self) -> Option<&str> {
        self.branch
            .as_deref()
            .map(|b| b.strip_prefix("refs/heads/").unwrap_or(b))
    }

    fn load(repo: &Repo, id: &str) -> Result<Option<Self>> {
        let path = repo.manifest(id);
        if path.is_symlink() || !path.is_file() {
            return Ok(None);
        }
        let Ok(m) = serde_json::from_slice::<Manifest>(&fs::read(path)?) else {
            return Ok(None);
        };
        let quarantine_ref = format!("refs/gitfacet/quarantine/{id}");
        if !valid_oid(&m.head)
            || !valid_oid(&m.old_remote)
            || !valid_oid(&m.new_remote)
            || !m.commits.iter().all(|c| valid_oid(c))
            || git_test(
                &repo.root,
                &["symbolic-ref", "-q", "--no-recurse", &quarantine_ref],
            )?
            || git(
                &repo.root,
                &["show-ref", "--hash", "--verify", &quarantine_ref],
            )
            .ok()
            .as_ref()
                != Some(&m.head)
        {
            return Ok(None);
        }
        let branch = m.branch.filter(|b| {
            let name = b.strip_prefix("refs/heads/").unwrap_or(b);
            git(
                &repo.root,
                &["check-ref-format", &format!("refs/heads/{name}")],
            )
            .is_ok()
        });
        let reason = m
            .reason
            .filter(|s| !s.contains(['/', '\\']) && !s.chars().any(char::is_control));
        Ok(Some(Self {
            id: id.into(),
            short_id: id[..12].into(),
            branch,
            reason_summary: describe(reason.as_deref().unwrap_or("unknown")).into(),
            reason,
            old_remote: m.old_remote,
            new_remote: m.new_remote,
            head: m.head,
            quarantine_ref,
            blocked_positions: m.blocked_positions,
            commits: m.commits,
        }))
    }
}

pub(super) fn records(repo: &Repo) -> Result<Vec<Record>> {
    let dir = repo.common.join("gitfacet/quarantine");
    let mut records = Vec::new();
    if dir.try_exists()? {
        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                if let Some(record) = Record::load(repo, id)? {
                    records.push(record);
                }
            }
        }
    }
    records.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(records)
}

fn resolve<'a>(records: &'a [Record], target: &str) -> Result<&'a Record> {
    let hex = !target.is_empty() && target.bytes().all(|c| c.is_ascii_hexdigit());
    if let Some(exact) = records.iter().find(|r| r.id.eq_ignore_ascii_case(target)) {
        return Ok(exact);
    }
    let matches: Vec<_> = records
        .iter()
        .filter(|r| {
            (hex && r
                .id
                .get(..target.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(target)))
                || r.name() == Some(target.strip_prefix("refs/heads/").unwrap_or(target))
        })
        .collect();
    match matches.as_slice() {
        [] => bail!("no matching quarantine. Run gfct quarantine list"),
        [record] => Ok(record),
        _ => bail!(
            "ambiguous quarantine. Matching IDs: {}",
            matches
                .iter()
                .map(|r| r.short_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn list(records: &[Record], json: bool) {
    if json {
        let items: Vec<_> = records
            .iter()
            .map(|r| {
                let mut item = json!(r);
                item["commits"] = json!(r.commits.len());
                item
            })
            .collect();
        println!("{}", json!({"version":1,"quarantines":items}));
    } else if records.is_empty() {
        println!("No active quarantines.");
    } else {
        for r in records {
            println!(
                "{}  {}  {} commits  {}  (blocked positions: {:?})",
                r.short_id,
                r.name().unwrap_or("(unknown)"),
                r.commits.len(),
                r.reason_summary,
                r.blocked_positions
            );
            println!("Next: gfct quarantine show {}", r.short_id);
        }
    }
}

#[derive(Serialize)]
struct Commit<'a> {
    oid: &'a str,
    subject: String,
    paths: Vec<String>,
    blocked: bool,
}

fn show(repo: &Repo, r: &Record, patch: bool, json: bool) -> Result<()> {
    let root = &repo.root;
    let mut commits = Vec::new();
    for (index, oid) in r.commits.iter().enumerate() {
        let subject = git(
            root,
            &[
                "show",
                "-s",
                "--no-show-signature",
                "--no-notes",
                "--format=%s",
                oid,
            ],
        )?;
        let bytes = git_bytes(
            root,
            &[
                "diff-tree",
                "--root",
                "-m",
                "--no-commit-id",
                "--name-only",
                "-r",
                "-z",
                oid,
            ],
        )?;
        let mut paths: Vec<_> = bytes
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        paths.sort();
        paths.dedup();
        commits.push(Commit {
            oid,
            subject,
            paths,
            blocked: r.blocked_positions.contains(&(index + 1)),
        });
    }
    if json {
        let mut item = json!(r);
        item["version"] = json!(1);
        item["commits"] = json!(commits);
        println!("{item}");
        return Ok(());
    }
    println!("Quarantine {}  {}", r.id, r.name().unwrap_or("(unknown)"));
    println!(
        "Reason: {} — {}",
        r.reason.as_deref().unwrap_or("unknown"),
        r.reason_summary
    );
    println!(
        "Old remote: {}\nNew remote: {}\nRef: {}",
        r.old_remote, r.new_remote, r.quarantine_ref
    );
    for c in &commits {
        let blocked = if c.blocked { " [BLOCKED]" } else { "" };
        println!(
            "{}{} {}",
            c.oid,
            blocked,
            crate::login::sanitize(&c.subject)
        );
        for path in &c.paths {
            println!("    {}", path.escape_default());
        }
        if patch {
            std::io::stdout().write_all(&git_bytes(
                root,
                &[
                    "show",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--stat",
                    "-p",
                    c.oid,
                ],
            )?)?;
        }
    }
    println!("Review before recovering individual commits:");
    println!("  git branch private-review {}", r.quarantine_ref);
    for c in &commits {
        println!("  git cherry-pick {}", c.oid);
    }
    println!("After review: gfct quarantine drop {}", r.short_id);
    Ok(())
}

fn remove(repo: &Repo, selected: &[Record], json: bool) -> Result<()> {
    let mut transaction = String::new();
    let mut pauses = Vec::new();
    let dir = repo.common.join("gfct-sync");
    if dir.try_exists()? {
        for file in fs::read_dir(&dir)? {
            let file = file?;
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("pause-") && name.ends_with(".json") && file.file_type()?.is_file()
            {
                if let Ok(j) = serde_json::from_slice::<Journal>(&fs::read(file.path())?) {
                    if j.id().is_ok_and(|id| selected.iter().any(|r| r.id == id)) {
                        pauses.push(file.path());
                    }
                }
            }
        }
    }
    // One no-deref transaction compares every old OID before releasing any pin.
    // Both names are constructed exclusively from the validated hex filename.
    for r in selected {
        let base = format!("refs/gitfacet/quarantine-base/{}", r.id);
        if git_test(&repo.root, &["symbolic-ref", "-q", "--no-recurse", &base])? {
            bail!("refusing to delete a symbolic quarantine base");
        }
        if git_test(&repo.root, &["show-ref", "--verify", "--quiet", &base])? {
            transaction.push_str(&format!("delete {base} {}\n", r.old_remote));
        } else {
            transaction.push_str(&format!("verify {base} {}\n", "0".repeat(40)));
        }
        transaction.push_str(&format!("delete {} {}\n", r.quarantine_ref, r.head));
    }
    if !transaction.is_empty() {
        state::update_refs(&repo.root, &transaction)?;
        for path in pauses {
            fs::remove_file(path)?;
        }
        for r in selected {
            fs::remove_file(repo.manifest(&r.id))?;
        }
        // An empty quarantine directory would still prevent sync --purge-local.
        let _ = fs::remove_dir(repo.common.join("gitfacet/quarantine"));
    }
    if json {
        let ids: Vec<_> = selected.iter().map(|r| &r.id).collect();
        println!("{}", json!({"version":1,"dropped":ids}));
    } else {
        println!(
            "Dropped {} quarantines. User branches preserved.",
            selected.len()
        );
    }
    Ok(())
}

pub fn run(cmd: QuarantineCommand) -> Result<()> {
    let repo = Repo::open().map_err(|_| anyhow::anyhow!("quarantine requires a Git worktree"))?;
    match cmd {
        QuarantineCommand::List { json } => list(&records(&repo)?, json),
        QuarantineCommand::Show {
            target,
            patch,
            json,
        } => show(&repo, resolve(&records(&repo)?, &target)?, patch, json)?,
        QuarantineCommand::Drop { target, json, .. } => {
            let _lock = repo.lock().map_err(|_| {
                anyhow::anyhow!("cannot acquire sync lock. Retry after gfct sync finishes")
            })?;
            if repo.journal().try_exists()? {
                bail!("sync recovery required. Run gfct sync before dropping quarantines");
            }
            let records = records(&repo)?;
            let selected = match target {
                Some(t) => std::slice::from_ref(resolve(&records, &t)?),
                None => records.as_slice(),
            };
            remove(&repo, selected, json)?;
        }
    }
    Ok(())
}
