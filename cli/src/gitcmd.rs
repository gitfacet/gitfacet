//! Command-scoped defaults shared by gfct's repository operations. Keep the
//! user's credential helpers available for the gateway.
use anyhow::{bail, Result};
use std::path::Path;
use std::process::Command;

const HARDENED: &[(&str, &str)] = &[
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("protocol.file.allow", "never"),
    ("protocol.ext.allow", "never"),
    ("http.followRedirects", "false"),
];

fn base_command(read_hooks_path: bool) -> Command {
    let mut cmd = Command::new("git");
    for &(key, value) in HARDENED {
        if read_hooks_path && key == "core.hooksPath" {
            continue;
        }
        cmd.arg("-c").arg(format!("{key}={value}"));
    }
    // Git gives this allowlist precedence over protocol.*.allow. Retain any
    // inherited restrictions without letting it enable file or ext.
    if let Some(allowed) = std::env::var_os("GIT_ALLOW_PROTOCOL") {
        let allowed = allowed.to_string_lossy();
        let protocols: Vec<_> = allowed
            .split(':')
            .filter(|p| !matches!(*p, "file" | "ext"))
            .collect();
        cmd.env("GIT_ALLOW_PROTOCOL", protocols.join(":"));
    }
    cmd
}

pub fn command() -> Command {
    base_command(false)
}

// Setup must see the real path to avoid overwriting a custom hook.
pub fn hooks_path_query() -> Command {
    let mut cmd = base_command(true);
    cmd.args(["config", "--path", "--get", "core.hooksPath"]);
    cmd
}

pub fn clone_options(cmd: &mut Command, args: &[String]) -> Result<()> {
    // git clone -c/--config writes local config, which cannot override git -c.
    // Mirror any operator override anywhere before `--` at command scope too,
    // preserving clone's usual persistence (including custom hooksPath for gfct setup).
    let mut redirects = "false";
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            break;
        }
        let setting = if arg == "-c" || arg == "--config" {
            i += 1;
            args.get(i).map(String::as_str)
        } else if let Some(rest) = arg.strip_prefix("--config=") {
            Some(rest)
        } else if let Some(rest) = arg.strip_prefix("-c").filter(|rest| rest.contains('=')) {
            Some(rest)
        } else {
            None
        };
        if let Some(setting) = setting {
            if let Some((key, value)) = setting.split_once('=') {
                if HARDENED.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
                    cmd.arg("-c").arg(setting);
                }
                if key.eq_ignore_ascii_case("http.followRedirects") {
                    redirects = value;
                }
            }
        }
        i += 1;
    }
    // Git has no wildcard switch for external checkout filters.
    mask_config(
        cmd,
        Path::new("."),
        r"^(http\..*\.followredirects|filter\..*\.(clean|smudge|process|required))$",
        redirects,
    )
}

pub fn remote_options(cmd: &mut Command, root: &Path) -> Result<()> {
    mask_config(cmd, root, r"^http\..*\.followredirects$", "false")
}

// URL-specific HTTP settings outrank the general followRedirects setting.
// Ask Git for just the configured keys, without reading files from the tree.
fn mask_config(cmd: &mut Command, root: &Path, pattern: &str, redirects: &str) -> Result<()> {
    let output = command()
        .current_dir(root)
        .args(["config", "--null", "--name-only", "--get-regexp", pattern])
        .output()?;
    match output.status.code() {
        Some(1) => return Ok(()), // No matching keys.
        Some(0) => {}
        _ => bail!("cannot read Git configuration"),
    }

    // Keep URL-specific keys out of argv and preserve inherited config.
    let count = std::env::var("GIT_CONFIG_COUNT").unwrap_or_default();
    let mut index: usize = if count.is_empty() { 0 } else { count.parse()? };
    for key in std::str::from_utf8(&output.stdout)?.split_terminator('\0') {
        let value = if key.starts_with("http.") {
            redirects
        } else if key.ends_with(".required") {
            "false"
        } else {
            ""
        };
        cmd.env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        index += 1;
    }
    cmd.env("GIT_CONFIG_COUNT", index.to_string());
    Ok(())
}
