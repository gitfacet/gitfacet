//! Recovery records and pins live in the common Git directory. A locked
//! operation owns one private namespace, including its detached worktree.
use super::*;
use crate::store::write_atomic;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub(super) fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    BeforeFetch,
    Replay,
    Prepared,
    FilesInstalled,
    Published,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
    pub version: u8,
    pub phase: Phase,
    pub binding: String,
    pub branch: String,
    #[serde(default)]
    pub isolated: bool,
    pub track: String,
    pub head: String,
    pub tracking: String,
    pub reflog: Vec<String>,
    pub old: Option<String>,
    pub new: Option<String>,
    pub candidate: Option<String>,
}

impl Journal {
    pub(super) fn id(&self) -> Result<String> {
        Ok(digest(&[
            "v1",
            &self.binding,
            &self.track,
            self.old.as_deref().context("missing base")?,
            &self.head,
            self.new.as_deref().context("missing tip")?,
        ]))
    }

    fn pins(&self) -> impl Iterator<Item = (String, &str)> {
        [
            ("head", Some(&self.head)),
            ("tracking", Some(&self.tracking)),
            ("old", self.old.as_ref()),
            ("candidate", self.candidate.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, value)| {
            value.map(|oid| (format!("refs/gitfacet/sync/{name}"), oid.as_str()))
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Transition {
    pub(super) remote_branch: String,
    pub(super) old_remote: String,
    pub(super) new_remote: String,
    binding: String,
    timestamp: i64,
}

pub(super) struct Repo {
    pub root: PathBuf,
    pub common: PathBuf,
    pub git_dir: PathBuf,
}

fn pin(root: &Path, name: &str, value: &str) -> Result<()> {
    if !valid_oid(value) {
        bail!("invalid pin");
    }
    if oid(root, name).as_deref().ok() != Some(value) {
        git(root, &["update-ref", "--no-deref", name, value, ""])?;
    }
    if oid(root, name)? != value || git(root, &["symbolic-ref", "-q", name]).is_ok() {
        bail!("unverified pin");
    }
    Ok(())
}

fn write(path: &Path, record: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(record)?;
    write_atomic(path, &data)?;
    #[cfg(unix)]
    fs::File::open(path.parent().context("missing parent")?)?.sync_all()?;
    Ok(())
}

impl Repo {
    pub fn open() -> SyncResult<Self> {
        Self::open_at(&std::env::current_dir()?)
    }

    pub fn open_at(cwd: &Path) -> SyncResult<Self> {
        let root = PathBuf::from(
            git(cwd, &["rev-parse", "--show-toplevel"]).map_err(|_| Stop::Unsupported)?,
        );
        let dir =
            |flag| git(&root, &["rev-parse", "--path-format=absolute", flag]).map(PathBuf::from);
        Ok(Self {
            common: dir("--git-common-dir")?,
            git_dir: dir("--git-dir")?,
            root,
        })
    }

    pub fn lock(&self) -> SyncResult<fs::File> {
        // Never unlink an advisory lock: waiters must all lock the same inode.
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.common.join("gfct-sync.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => Err(Stop::Retry),
            Err(_) => Err(Stop::Local),
        }
    }

    fn dir(&self) -> PathBuf {
        self.common.join("gfct-sync")
    }
    pub fn journal(&self) -> PathBuf {
        self.dir().join("journal.json")
    }
    pub fn tmp(&self) -> PathBuf {
        self.dir().join("replay")
    }
    pub fn autostash_tmp(&self) -> PathBuf {
        self.dir().join("autostash-dry")
    }
    pub(super) fn manifest(&self, id: &str) -> PathBuf {
        self.common
            .join("gitfacet/quarantine")
            .join(format!("{id}.json"))
    }

    fn ledger(&self) -> PathBuf {
        self.common.join("gitfacet/rewrites.json")
    }

    pub(super) fn transitions(&self) -> Result<Vec<Transition>> {
        let path = self.ledger();
        if !path.try_exists()? {
            return Ok(Vec::new());
        }
        let entries: Vec<Transition> = serde_json::from_slice(&fs::read(path)?)?;
        if entries.len() > 200
            || entries
                .iter()
                .any(|e| !valid_oid(&e.old_remote) || !valid_oid(&e.new_remote))
        {
            bail!("invalid transition ledger");
        }
        Ok(entries)
    }

    pub fn record(&self, target: &Target, binding: &str, old: &str, new: &str) -> Result<()> {
        if old == new {
            return Ok(());
        }
        let mut entries = self.transitions().unwrap_or_default();
        entries.push(Transition {
            remote_branch: target.merge_ref.clone(),
            old_remote: old.to_owned(),
            new_remote: new.to_owned(),
            binding: binding.to_owned(),
            timestamp: crate::login::now(),
        });
        if entries.len() > 200 {
            entries.remove(0);
        }
        write(&self.ledger(), &entries)
    }

    /// Follow verified transitions backwards from known tracking tips only.
    /// A ledger entry from a different gateway, profile or remote branch is
    /// never evidence of this branch's fork, even with overlapping objects.
    pub fn previous_tips(
        &self,
        target: &Target,
        binding: &str,
        tips: &mut Vec<String>,
    ) -> SyncResult<()> {
        for entry in self
            .transitions()
            .map_err(|_| Stop::Base)?
            .into_iter()
            .rev()
        {
            if entry.remote_branch != target.merge_ref
                || entry.binding != binding
                || tips.contains(&entry.old_remote)
                // Purge can remove retired objects. The ledger is evidence,
                // never a reason to retain or re-fetch an unreachable commit.
                || git(&self.root, &["cat-file", "-e", &entry.old_remote]).is_err()
            {
                continue;
            }
            // Manual fast-forwards can bridge two recorded transitions.
            if tips.contains(&entry.new_remote)
                || (git(&self.root, &["cat-file", "-e", &entry.new_remote]).is_ok()
                    && ancestor(&self.root, &entry.new_remote, &tips[0])?)
            {
                tips.push(entry.old_remote);
            }
        }
        Ok(())
    }

    /// `git reflog show` omits the old side of the first recorded fetch.
    /// That can be the only evidence of O after an interrupted or stale check.
    pub fn tracking_history(&self, track: &str) -> SyncResult<Vec<String>> {
        let path = self.common.join("logs").join(track);
        if !path.try_exists()? {
            return Ok(git(&self.root, &["reflog", "show", "--format=%H", track])?
                .lines()
                .map(str::to_owned)
                .collect());
        }
        let bytes = fs::read(path)?;
        let mut tips = Vec::new();
        for row in bytes
            .split(|b| *b == b'\n')
            .rev()
            .filter(|row| !row.is_empty())
        {
            let mut fields = row.split(|b| *b == b' ');
            let mut next = || {
                fields
                    .next()
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .filter(|s| valid_oid(s))
                    .ok_or(Stop::Base)
            };
            let old = next()?;
            let new = next()?;
            if tips.is_empty() {
                tips.push(new.to_owned());
            } else if tips.last().map(String::as_str) != Some(new) {
                return Err(Stop::Base);
            }
            if old.bytes().all(|b| b == b'0') {
                break;
            }
            tips.push(old.to_owned());
        }
        Ok(tips)
    }

    pub fn save(&self, j: &Journal) -> Result<()> {
        write(&self.journal(), j)?;
        for (reference, value) in j.pins() {
            pin(&self.root, &reference, value)?;
        }
        Ok(())
    }

    pub fn remove_worktree(&self) -> Result<()> {
        self.remove_worktree_at(&self.tmp())
    }

    pub fn remove_worktree_at(&self, tmp: &Path) -> Result<()> {
        let name = tmp.to_str().context("invalid worktree")?;
        if tmp.try_exists()?
            || git(&self.root, &["worktree", "list", "--porcelain"])?
                .lines()
                .any(|line| line.strip_prefix("worktree ") == Some(name))
        {
            git(&self.root, &["worktree", "remove", "--force", name])?;
        }
        Ok(())
    }

    pub fn finish(&self, j: &Journal) -> Result<()> {
        self.remove_worktree()?;
        let _ = self.remove_worktree_at(&self.autostash_tmp());
        for (reference, value) in j.pins() {
            if oid(&self.root, &reference).is_ok() {
                git(
                    &self.root,
                    &["update-ref", "--no-deref", "-d", &reference, value],
                )?;
            }
        }
        fs::remove_file(self.journal())?;
        Ok(())
    }

    fn complete(&self, j: &Journal) -> Result<()> {
        if oid(&self.root, &j.branch)? != *j.candidate.as_ref().context("missing candidate")?
            || (!j.isolated
                && (git(&self.root, &["symbolic-ref", "HEAD"])? != j.branch || !clean(&self.root)?))
        {
            bail!("installation incomplete");
        }
        let id = j.id()?;
        pin(&self.root, &format!("refs/gitfacet/backup/{id}"), &j.head)?;
        write(&self.dir().join("completed").join(format!("{id}.json")), j)?;
        self.anchor(j)?;
        self.finish(j)
    }

    pub fn anchor(&self, j: &Journal) -> Result<()> {
        write(
            &self.dir().join(format!("anchor-{}.json", j.binding)),
            &j.new,
        )?;
        if let Some(new) = &j.new {
            if j.track.starts_with("refs/remotes/origin/") {
                let key = digest(&[&j.track]);
                write(&self.dir().join(format!("track-anchor-{key}.json")), new)?;
            }
        }
        Ok(())
    }

    pub fn last_anchor(&self, binding: &str) -> Result<Option<String>> {
        let path = self.dir().join(format!("anchor-{binding}.json"));
        if !path.try_exists()? {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
    }

    pub fn track_anchor(&self, track: &str) -> Result<Option<String>> {
        let key = digest(&[track]);
        let path = self.dir().join(format!("track-anchor-{key}.json"));
        if !path.try_exists()? {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
    }

    /// Reconcile before checking dirt: files may already have been installed.
    /// An ambiguous index/worktree is never overwritten, even if HEAD is L.
    pub fn recover(&self) -> Result<Option<Journal>> {
        if !self.journal().try_exists()? {
            return Ok(None);
        }
        let data = fs::read(self.journal())?;
        let raw: serde_json::Value = serde_json::from_slice(&data)?;
        // The first implementation left unversioned snapshots behind. Only
        // discard one if both original refs still prove no fetch or install
        // needs recovery. Ambiguous legacy installs require manual review.
        if raw.get("version").is_none()
            && raw["phase"] == "before_fetch"
            && raw["branch"] == git(&self.root, &["symbolic-ref", "--short", "HEAD"])?
            && raw["head"] == oid(&self.root, "HEAD")?
            && raw["tracking"] == oid(&self.root, "@{upstream}")?
        {
            fs::remove_file(self.journal())?;
            return Ok(None);
        }
        let mut j: Journal = serde_json::from_value(raw)?;
        if j.version != 1
            || j.binding.len() != 64
            || !j.binding.bytes().all(|b| b.is_ascii_hexdigit())
            || !valid_oid(&j.head)
            || !valid_oid(&j.tracking)
            || !j.branch.starts_with("refs/heads/")
            || git(&self.root, &["check-ref-format", &j.branch]).is_err()
            || git_test(&self.root, &["symbolic-ref", "-q", &j.branch])?
            || (!j.isolated && git(&self.root, &["symbolic-ref", "HEAD"])? != j.branch)
        {
            bail!("unrecognized recovery state");
        }
        let current = oid(&self.root, &j.branch)?;
        match j.phase {
            Phase::Prepared | Phase::FilesInstalled | Phase::Published => {
                if Some(&current) == j.candidate.as_ref() {
                    j.phase = Phase::Published;
                    self.complete(&j)?;
                    return Ok(None);
                }
                if j.phase == Phase::Published || (!j.isolated && !clean(&self.root)?) {
                    bail!("interrupted checkout");
                }
            }
            Phase::BeforeFetch | Phase::Replay => {}
        }
        if current != j.head {
            bail!("branch changed");
        }
        self.remove_worktree()?;
        // A clean checkout still at L proves an interrupted candidate was
        // never published. A resumed rebase may recreate a different OID.
        if let Some(candidate) = j.candidate.take() {
            let reference = "refs/gitfacet/sync/candidate";
            if oid(&self.root, reference).is_ok() {
                git(
                    &self.root,
                    &["update-ref", "--no-deref", "-d", reference, &candidate],
                )?;
            }
        }
        // Keep the pre-fetch evidence and pins until a new classification.
        Ok(Some(j))
    }

    pub fn quarantine(
        &self,
        j: &Journal,
        commits: &[String],
        blocked: usize,
        reason: &str,
    ) -> Result<String> {
        let id = j.id()?;
        let reference = format!("refs/gitfacet/quarantine/{id}");
        let old = j.old.as_ref().context("missing old tip")?;
        pin(&self.root, &reference, &j.head)?;
        pin(
            &self.root,
            &format!("refs/gitfacet/quarantine-base/{id}"),
            old,
        )?;
        let manifest = serde_json::json!({
            "version":1,"branch":j.branch,"old_remote":old,"new_remote":j.new,"head":j.head,
            "commits":commits,"blocked_positions":[blocked+1],"reason":reason,
            "range":format!("{old}..{reference}"),
            "recovery":[format!("git log {old}..{reference}"),"git show <oid>",format!("git branch private-review {reference}")]
        });
        let path = self.manifest(&id);
        write(&path, &manifest)?;
        if serde_json::from_slice::<serde_json::Value>(&fs::read(path)?)? != manifest {
            bail!("manifest readback failed");
        }
        write(&self.dir().join(format!("pause-{}.json", j.binding)), j)?;
        Ok(reference)
    }

    pub fn paused(&self, j: &Journal, out: &mut SyncOutput) -> Result<bool> {
        let path = self.dir().join(format!("pause-{}.json", j.binding));
        if !path.try_exists()? {
            return Ok(false);
        }
        let paused: Journal = serde_json::from_slice(&fs::read(&path)?)?;
        if paused.head != j.head {
            fs::remove_file(path)?;
            return Ok(false);
        }
        let id = paused.id()?;
        let reference = format!("refs/gitfacet/quarantine/{id}");
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(self.manifest(&id))?)?;
        let old = paused.old.context("missing old tip")?;
        let new = paused.new.context("missing new tip")?;
        if oid(&self.root, &reference)? != j.head
            || oid(&self.root, &format!("refs/gitfacet/quarantine-base/{id}"))? != old
            || manifest["head"] != j.head
            || manifest["old_remote"] != old
            || manifest["new_remote"] != new
        {
            bail!("inconsistent quarantine");
        }
        out.transition = Some(if old == new {
            "unchanged"
        } else if git_test(&self.root, &["merge-base", "--is-ancestor", &old, &new])? {
            "fast_forward"
        } else {
            "rewrite"
        });
        out.old_remote = Some(old);
        out.new_remote = Some(new);
        out.quarantine_ref = Some(reference);
        Ok(true)
    }

    // read-tree can overwrite ignored files. Include file/directory
    // replacements in both directions and compare literal Git path bytes.
    fn collides(&self, head: &str, candidate: &str) -> Result<bool> {
        let ignored = git_bytes(
            &self.root,
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
            ],
        )?;
        if ignored.is_empty() {
            return Ok(false);
        }
        let names: std::collections::BTreeSet<_> = ignored
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .collect();
        let added = git_bytes(
            &self.root,
            &[
                "diff",
                "--diff-filter=A",
                "--no-renames",
                "--name-only",
                "-z",
                head,
                candidate,
            ],
        )?;
        for path in added.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            if names.contains(path)
                || path
                    .iter()
                    .enumerate()
                    .any(|(i, b)| *b == b'/' && names.contains(&path[..i]))
            {
                return Ok(true);
            }
            let prefix = [path, b"/"].concat();
            if names
                .range(prefix.as_slice()..)
                .next()
                .is_some_and(|name| name.starts_with(&prefix))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn install(&self, j: &mut Journal, candidate: &str) -> SyncResult<()> {
        let new = j.new.as_deref().ok_or(Stop::Local)?;
        let root = &self.root;
        if oid(root, &j.track).as_deref().ok() != Some(new)
            || oid(root, &j.branch).as_ref().ok() != Some(&j.head)
            || (!j.isolated && git(root, &["symbolic-ref", "HEAD"])? != j.branch)
        {
            return Err(Stop::Retry);
        }
        if !j.isolated && (!clean(root)? || self.collides(&j.head, candidate)?) {
            return Err(Stop::Dirty);
        }
        j.phase = Phase::Prepared;
        j.candidate = Some(candidate.to_owned());
        self.save(j)?;
        if j.isolated {
            // The detached replay tree never owns this branch. Recheck for a
            // linked checkout immediately before the compare-and-swap.
            branches::ensure_free(root, &j.branch)?;
        } else {
            if git(root, &["read-tree", "-m", "-u", &j.head, candidate]).is_err() {
                return Err(if clean(root)? {
                    Stop::Dirty
                } else {
                    Stop::Recovery
                });
            }
            j.phase = Phase::FilesInstalled;
            write(&self.journal(), j).map_err(|_| Stop::Recovery)?;
        }
        // Both compares and publication share a single reference transaction.
        let transaction = format!(
            "verify {} {new}\nupdate {} {candidate} {}\n",
            j.track, j.branch, j.head
        );
        if update_refs(root, &transaction).is_err() {
            if j.isolated {
                return Err(Stop::Retry);
            }
            if oid(root, "HEAD")? != j.head
                || git(root, &["symbolic-ref", "HEAD"])? != j.branch
                || !git_test(root, &["diff", "--cached", "--quiet", candidate])?
                || !git_test(root, &["diff", "--quiet"])?
                || git(root, &["read-tree", "-m", "-u", candidate, &j.head]).is_err()
                || !clean(root)?
            {
                return Err(Stop::Recovery);
            }
            j.phase = Phase::Prepared;
            return Err(Stop::Retry);
        }
        j.phase = Phase::Published;
        write(&self.journal(), j)
            .and_then(|_| self.complete(j))
            .map_err(|_| Stop::Recovery)
    }

    fn release_backups(&self) -> Result<()> {
        let refs = git(
            &self.root,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/gitfacet/backup",
            ],
        )?;
        let mut deletes = String::new();
        for line in refs.lines() {
            let (reference, value) = line.split_once(' ').context("invalid backup")?;
            let id = reference
                .strip_prefix("refs/gitfacet/backup/")
                .context("invalid backup ref")?;
            let path = self.dir().join("completed").join(format!("{id}.json"));
            let record: Journal = serde_json::from_slice(&fs::read(path)?)?;
            if record.version != 1
                || record.phase != Phase::Published
                || record.id()? != id
                || record.head != value
                || git(&self.root, &["symbolic-ref", "-q", reference]).is_ok()
            {
                bail!("unverified backup");
            }
            deletes.push_str(&format!("delete {reference} {value}\n"));
        }
        if !deletes.is_empty() {
            update_refs(&self.root, &deletes)?;
        }
        Ok(())
    }

    pub fn purge(&self, purge: &mut &'static str, synchronized: &[String]) -> SyncResult<()> {
        let root = &self.root;
        let allowed = || -> Result<bool> {
            Ok(self.common == self.git_dir
                && !self.journal().try_exists()?
                && (!self.common.join("gitfacet/quarantine").try_exists()?
                    || fs::read_dir(self.common.join("gitfacet/quarantine"))?
                        .next()
                        .is_none())
                && !self.common.join("objects/info/alternates").try_exists()?
                && !self.common.join("objects").is_symlink()
                && std::env::var_os("GIT_ALTERNATE_OBJECT_DIRECTORIES").is_none()
                && std::env::var_os("GIT_OBJECT_DIRECTORY").is_none()
                && git(root, &["worktree", "list", "--porcelain"])?
                    .lines()
                    .filter(|s| s.starts_with("worktree "))
                    .count()
                    == 1
                && git(
                    root,
                    &[
                        "for-each-ref",
                        "refs/gitfacet/quarantine",
                        "refs/gitfacet/quarantine-base",
                        "refs/gitfacet/sync",
                    ],
                )?
                .is_empty()
                && clean(root)?)
        };
        if !allowed().unwrap_or(false) || self.release_backups().is_err() {
            return Err(Stop::Purge);
        }
        *purge = "failed";
        let mut refs = std::collections::BTreeSet::from(["HEAD".to_owned()]);
        for reference in synchronized {
            if oid(root, reference).is_ok() {
                refs.insert(reference.clone());
            }
        }
        let mut expire = vec![
            "reflog".to_owned(),
            "expire".to_owned(),
            "--expire-unreachable=now".to_owned(),
            "--".to_owned(),
        ];
        expire.extend(refs);
        let expire_args: Vec<_> = expire.iter().map(String::as_str).collect();
        git(root, &expire_args)
            .map(|_| ())
            .and_then(|_| {
                git(
                    root,
                    &[
                        "-c",
                        "gc.reflogExpire=never",
                        "-c",
                        "gc.reflogExpireUnreachable=never",
                        "gc",
                        "--prune=now",
                    ],
                )
                .map(|_| ())
            })
            .map_err(|_| Stop::Purge)?;
        *purge = "completed";
        Ok(())
    }
}

pub(super) fn update_refs(root: &Path, commands: &str) -> Result<()> {
    let mut child = command(root)
        .args(["update-ref", "--no-deref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .context("missing pipe")?
        .write_all(commands.as_bytes());
    let status = child.wait()?;
    written?;
    if !status.success() {
        bail!("reference transaction failed");
    }
    Ok(())
}
