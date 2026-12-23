use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::gitcmd;
use acl::push_policy::needs_text;
use acl::{TreeFile, ValidateOptions};
use anyhow::{bail, Context, Result};
use clap::Args;

#[derive(Args)]
pub struct ValidateArgs {
    /// Repository or directory to inspect.
    #[arg(default_value = ".")]
    pub path: PathBuf,
    /// Validate the backwards-compatible read format.
    #[arg(long)]
    pub read_compat: bool,
    /// Emit a JSON report.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: ValidateArgs) -> Result<std::process::ExitCode> {
    let path = args
        .path
        .canonicalize()
        .with_context(|| format!("cannot access validation path {}", args.path.display()))?;
    if !path.is_dir() {
        bail!("validation path is not a directory: {}", path.display());
    }
    let files = collect_files(&path)?;
    let report = acl::validate_tree(
        &files,
        &ValidateOptions {
            strict: !args.read_compat,
        },
    );
    if args.json {
        #[derive(serde::Serialize)]
        struct Output<'a> {
            valid: bool,
            mode: &'a str,
            files_checked: usize,
            identities: usize,
            groups: usize,
            permissions_files: usize,
            repository_admins: &'a [String],
            issues: &'a [acl::ValidationIssue],
        }
        let out = Output {
            valid: report.valid,
            mode: if args.read_compat {
                "read-compat"
            } else {
                "strict"
            },
            files_checked: report.files_checked,
            identities: report.identities,
            groups: report.groups,
            permissions_files: report.permissions_files,
            repository_admins: &report.repository_admins,
            issues: &report.issues,
        };
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else if report.valid {
        let suffix = if args.read_compat {
            " (read-compat mode)"
        } else {
            ""
        };
        println!(
            "ok: {} permission file(s) valid ({} identities, {} groups, {} repository admin(s)){}",
            report.files_checked,
            report.identities,
            report.groups,
            report.repository_admins.len(),
            suffix
        );
    } else {
        for i in &report.issues {
            eprintln!("{}: {}: {}", i.path, i.code, i.message);
        }
        eprintln!("validation failed: {} issue(s)", report.issues.len());
    }
    Ok(if report.valid {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    })
}

fn collect_files(root: &Path) -> Result<Vec<TreeFile>> {
    let git_root = gitcmd::command()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim()))
        .and_then(|p| p.canonicalize().ok())
        .filter(|p| p == root);
    let paths = if git_root.is_some() {
        let output = gitcmd::command()
            .arg("-C")
            .arg(root)
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ])
            .output()
            .context("cannot list Git worktree files")?;
        if !output.status.success() {
            bail!("cannot list Git worktree files");
        }
        output
            .stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).replace('\\', "/"))
            .collect::<BTreeSet<_>>()
    } else {
        let mut out = BTreeSet::new();
        collect_plain(root, root, &mut out)?;
        out
    };
    let submodules = if git_root.is_some() {
        let output = gitcmd::command()
            .arg("-C")
            .arg(root)
            .args(["ls-files", "-z", "--stage"])
            .output()
            .context("cannot inspect Git index")?;
        if !output.status.success() {
            bail!("cannot inspect Git index");
        }
        let mut out = BTreeSet::new();
        for rec in output.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let s = String::from_utf8_lossy(rec);
            if s.starts_with("160000 ") {
                if let Some(path) = s.split_once('\t').map(|(_, p)| p.to_string()) {
                    out.insert(path);
                }
            }
        }
        out
    } else {
        BTreeSet::new()
    };
    let mut result = Vec::new();
    for rel in paths {
        let full = root.join(&rel);
        let meta = match std::fs::symlink_metadata(&full) {
            Ok(m) => m,
            Err(_) => {
                if submodules.contains(&rel) {
                    result.push(TreeFile {
                        path: rel,
                        size: 0,
                        text: None,
                        is_symlink: false,
                        is_submodule: true,
                    });
                }
                continue;
            }
        };
        let symlink = meta.file_type().is_symlink();
        let submodule = submodules.contains(&rel);
        let mut size = if meta.is_file() { meta.len() } else { 0 };
        let text = if symlink {
            let target = std::fs::read_link(&full)
                .with_context(|| format!("cannot read symbolic link {}", full.display()))?
                .into_os_string();
            size = target.as_encoded_bytes().len() as u64;
            target.into_string().ok()
        } else if !submodule
            && meta.is_file()
            && needs_text(&rel)
            && size <= acl::MAX_RIGHTS_FILE_BYTES
        {
            std::fs::read(&full)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
        } else {
            None
        };
        result.push(TreeFile {
            path: rel,
            size,
            text,
            is_symlink: symlink,
            is_submodule: submodule,
        });
    }
    result.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

fn collect_plain(root: &Path, dir: &Path, out: &mut BTreeSet<String>) -> Result<()> {
    let mut entries = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read directory {}", dir.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let full = entry.path();
        let rel = full
            .strip_prefix(root)
            .expect("walked path is below root")
            .to_string_lossy()
            .replace('\\', "/");
        let meta = std::fs::symlink_metadata(&full)?;
        if meta.file_type().is_symlink() || meta.is_file() {
            out.insert(rel);
        } else if meta.is_dir() {
            collect_plain(root, &full, out)?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn validate_reports_a_non_utf8_symlink_target_as_an_encoding_error() {
        let root = std::env::temp_dir().join(format!("gfct-link-encoding-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(".permissions"),
            "version: 2\nsymlinks: intra-facet\ngrants:\n  alice: admin\n",
        )
        .unwrap();
        let target = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
        std::os::unix::fs::symlink(target, root.join("link")).unwrap();

        let files = collect_files(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let files = files.unwrap();
        let link = files.iter().find(|f| f.path == "link").unwrap();
        assert!(link.is_symlink);
        assert_eq!((link.size, link.text.as_deref()), (8, None));
        let report = acl::validate_tree(&files, &ValidateOptions::default());
        let why: Vec<&str> = report
            .issues
            .iter()
            .filter(|i| i.path == "link")
            .map(|i| i.message.as_str())
            .collect();
        assert_eq!(why, [acl::symlink::TargetError::Encoding.explanation()]);
    }
}
