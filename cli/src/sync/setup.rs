use super::Repo;
use crate::store;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MARKER: &str = "# managed-by: gfct pre-rebase-guard";
const INVOCATION: &str = "internal pre-rebase-guard";

fn custom_dir(repo: &Repo) -> Result<Option<PathBuf>> {
    // The usual sync command deliberately masks core.hooksPath.
    let output = Command::new("git")
        .current_dir(&repo.root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["config", "--path", "--get", "core.hooksPath"])
        .output()?;
    match output.status.code() {
        Some(1) => Ok(None),
        Some(0) => {
            let path = String::from_utf8(output.stdout)?;
            let path = path.trim_end_matches('\n');
            Ok((!path.is_empty()).then(|| repo.root.join(path)))
        }
        _ => bail!("cannot determine core.hooksPath"),
    }
}

pub(super) fn state(repo: &Repo) -> Result<&'static str> {
    let custom = custom_dir(repo)?;
    let path = custom
        .as_ref()
        .map(|dir| dir.join("pre-rebase"))
        .unwrap_or_else(|| repo.common.join("hooks/pre-rebase"));
    let mut installed = fs::read_to_string(&path).is_ok_and(|s| s.contains(INVOCATION));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        installed = installed
            && fs::metadata(&path)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false);
    }
    if installed {
        Ok("installed")
    } else if custom.is_some() {
        Ok("custom_hooks_path")
    } else {
        Ok("missing")
    }
}

pub fn run(cwd: &Path, force: bool) -> Result<()> {
    let repo = Repo::open_at(cwd).map_err(|_| anyhow::anyhow!("setup requires a Git worktree"))?;
    let exe = std::env::current_exe()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let path = exe
        .to_str()
        .context("non-UTF-8 executable path")?
        .replace('\'', "'\\''");
    let manual = |reason: &str| {
        anyhow::anyhow!(
            r#"{reason}. Existing hooks left untouched.
Add this to your pre-rebase hook (propagate its failure if you chain other commands):
GFCT='{path}'; if [ -x "$GFCT" ]; then "$GFCT" {INVOCATION} "$@"; elif command -v gfct >/dev/null 2>&1; then gfct {INVOCATION} "$@"; fi"#
        )
    };
    let custom = custom_dir(&repo)?;
    let dir = custom.clone().unwrap_or_else(|| repo.common.join("hooks"));
    let hook = dir.join("pre-rebase");
    if hook.try_exists()? || hook.is_symlink() {
        let bytes = fs::read(&hook)?;
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains(MARKER) {
            if text.contains(INVOCATION) {
                println!("GitFacet pre-rebase guard already configured.");
                return Ok(());
            }
            if !force {
                return Err(manual(if custom.is_some() {
                    "Custom core.hooksPath detected (e.g. Husky or pre-commit)"
                } else {
                    "Found an existing unowned pre-rebase hook"
                }));
            }
        }
    } else if custom.is_some() && !force {
        return Err(manual(
            "Custom core.hooksPath detected (e.g. Husky or pre-commit)",
        ));
    }
    let script = format!(
        r#"#!/bin/sh
{MARKER}
GFCT='{path}'
if [ -x "$GFCT" ]; then
  exec "$GFCT" {INVOCATION} "$@"
elif command -v gfct >/dev/null 2>&1; then
  exec gfct {INVOCATION} "$@"
fi
exit 0
"#
    );
    store::write_hook(&hook, script.as_bytes())?;
    println!("Installed GitFacet pre-rebase guard.");
    Ok(())
}
