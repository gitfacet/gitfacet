use crate::gitcmd;
use anyhow::Result;
use std::path::Path;
use std::process::{Command, ExitCode};

#[derive(clap::Args)]
pub struct CloneArgs {
    url: String,
    directory: Option<String>,
    /// Git clone options. Put explicit -c key=value overrides first.
    #[arg(last = true)]
    git_args: Vec<String>,
}

fn command(args: &CloneArgs) -> Result<Command> {
    let mut cmd = gitcmd::command();
    // Like Git, treat a colon before the first slash as a remote (including
    // scp syntax). Only a directly requested local source can use file.
    let local_path = !args.url.split('/').next().unwrap_or_default().contains(':')
        && (Path::new(&args.url).exists() || Path::new(&format!("{}.git", args.url)).exists());
    if args.url.starts_with("file://") || local_path {
        cmd.args(["-c", "protocol.file.allow=user"]);
    }
    gitcmd::clone_options(&mut cmd, &args.git_args)?;
    cmd.arg("clone")
        .args(&args.git_args)
        .arg("--")
        .arg(&args.url)
        .args(&args.directory);
    Ok(cmd)
}

pub fn run(args: CloneArgs) -> Result<ExitCode> {
    let status = command(&args)?.status()?;
    if !status.success() {
        return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
    }
    if args
        .git_args
        .iter()
        .any(|a| matches!(a.as_str(), "--bare" | "--mirror"))
    {
        return Ok(ExitCode::SUCCESS);
    }
    let directory = if let Some(dir) = args.directory.as_deref() {
        dir
    } else {
        let url = args.url.trim_end_matches('/');
        let name = url
            .strip_suffix("/.git")
            .unwrap_or(url)
            .rsplit(['/', ':'])
            .next()
            .unwrap_or_default();
        let name = name.strip_suffix(".git").unwrap_or(name);
        if matches!(name, "" | "." | "..") {
            eprintln!(
                "gfct: warning: cannot infer clone directory. Run gfct setup in the checkout."
            );
            return Ok(ExitCode::SUCCESS);
        }
        name
    };
    let target = Path::new(directory);
    if target.join(".git").exists() {
        if let Err(e) = crate::sync::setup::run(target, false) {
            eprintln!("gfct: warning: clone succeeded but guard setup failed: {e:#}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_sets_defaults_before_operator_overrides_and_clone_options() {
        let args = CloneArgs {
            url: "https://git.example.test/repo.git".into(),
            directory: Some("checkout".into()),
            git_args: vec![
                "-c".into(),
                "http.followRedirects=initial".into(),
                "--quiet".into(),
            ],
        };
        let cmd = command(&args).unwrap();
        let argv: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            argv,
            [
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "protocol.file.allow=never",
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "http.followRedirects=false",
                "-c",
                "http.followRedirects=initial",
                "clone",
                "-c",
                "http.followRedirects=initial",
                "--quiet",
                "--",
                &args.url,
                "checkout",
            ]
        );
    }
}
