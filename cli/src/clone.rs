use anyhow::Result;
use std::path::Path;
use std::process::{Command, ExitCode};

#[derive(clap::Args)]
pub struct CloneArgs {
    url: String,
    directory: Option<String>,
    /// Additional options passed through to git clone.
    #[arg(last = true)]
    git_args: Vec<String>,
}

pub fn run(args: CloneArgs) -> Result<ExitCode> {
    let status = Command::new("git")
        .arg("clone")
        .args(&args.git_args)
        .arg("--")
        .arg(&args.url)
        .args(&args.directory)
        .status()?;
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
