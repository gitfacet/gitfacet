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

fn is_windows_drive_path(url: &str) -> bool {
    let bytes = url.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn allows_local_file_transport(url: &str, path_exists: impl Fn(&str) -> bool) -> bool {
    if url.starts_with("file://") {
        return true;
    }
    // Like Git, treat a colon before the first slash as a remote (including
    // scp syntax), except for a Windows drive prefix such as C:\ or C:/.
    let local_candidate =
        is_windows_drive_path(url) || !url.split('/').next().unwrap_or_default().contains(':');
    local_candidate && (path_exists(url) || path_exists(&format!("{url}.git")))
}

fn command(args: &CloneArgs) -> Result<Command> {
    let mut cmd = gitcmd::command();
    // Only a directly requested local source can use file.
    if allows_local_file_transport(&args.url, |p| Path::new(p).exists()) {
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
    fn windows_drive_paths_are_treated_as_local_sources() {
        assert!(allows_local_file_transport(r"C:\repos\brain", |p| p == r"C:\repos\brain"));
        assert!(allows_local_file_transport("C:/repos/brain", |p| p == "C:/repos/brain"));
        assert!(!allows_local_file_transport(
            "git@github.com:org/repo.git",
            |_| true
        ));
        assert!(!allows_local_file_transport(
            "https://git.example.test/repo.git",
            |_| true
        ));
        assert!(!allows_local_file_transport("ext::sh -c id", |_| true));
    }

    #[test]
    fn clone_config_overrides_match_all_git_spellings_and_positions() {
        for git_args in [
            vec![
                "--quiet".into(),
                "-c".into(),
                "http.followRedirects=initial".into(),
            ],
            vec!["--config".into(), "http.followRedirects=initial".into()],
            vec!["--config=http.followRedirects=initial".into()],
            vec!["-chttp.followRedirects=initial".into()],
        ] {
            let args = CloneArgs {
                url: "https://git.example.test/repo.git".into(),
                directory: Some("checkout".into()),
                git_args,
            };
            let cmd = command(&args).unwrap();
            let argv: Vec<_> = cmd
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            let clone_idx = argv.iter().position(|a| a == "clone").unwrap();
            assert!(
                argv[..clone_idx]
                    .windows(2)
                    .any(|w| w == ["-c", "http.followRedirects=initial"]),
                "missing mirrored override in {argv:?}"
            );
        }
        let after_dd = CloneArgs {
            url: "https://git.example.test/repo.git".into(),
            directory: Some("checkout".into()),
            git_args: vec![
                "--".into(),
                "-c".into(),
                "http.followRedirects=initial".into(),
            ],
        };
        let cmd = command(&after_dd).unwrap();
        let argv: Vec<_> = cmd
            .get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let clone_idx = argv.iter().position(|a| a == "clone").unwrap();
        assert!(!argv[..clone_idx]
            .iter()
            .any(|a| a == "http.followRedirects=initial"));
    }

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
