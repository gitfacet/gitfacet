//! Where job commands run: one hardened container per job, or a scrubbed shell on this machine.
use anyhow::{bail, ensure, Context, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use crate::policy::EnvVar;
use crate::process::{self, Log, Outcome};
use crate::redact::Redactor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Executor {
    Docker,
    Podman,
    /// No isolation of its own: only for single-use VMs and pods.
    SandboxShell,
}

/// Reads NUL-terminated `NAME=value` records from stdin up to an empty record, then runs the job.
/// Values therefore never appear in argv, in `docker inspect` or in a file, and may span lines.
/// Merging stderr here keeps the container engine from splitting a secret across two streams.
const PRELUDE: &str = r#"set -euo pipefail
while :; do
  IFS= read -r -d '' record || exit 1
  [ -n "$record" ] || break
  export "$record"
done
unset record
exec bash --noprofile --norc -euo pipefail /work/commands.sh </dev/null 2>&1"#;

pub fn encode_env(env: &[EnvVar]) -> Zeroizing<Vec<u8>> {
    let size = env
        .iter()
        .map(|(k, v)| k.len() + v.len() + 2)
        .sum::<usize>()
        + 1;
    // Exact capacity: no reallocation leaves an unwiped copy behind.
    let mut out = Zeroizing::new(Vec::with_capacity(size));
    for (name, value) in env {
        out.extend_from_slice(name.as_bytes());
        out.push(b'=');
        out.extend_from_slice(value);
        out.push(0);
    }
    out.push(0);
    out
}

pub struct ContainerSpec<'a> {
    pub name: &'a str,
    pub job_id: &'a str,
    pub image: &'a str,
    /// Host directory mounted at `/work`.
    pub work: &'a Path,
    pub uid: u32,
    pub gid: u32,
    pub podman: bool,
    /// See [`Executor::rootless_docker`].
    pub rootless_docker: bool,
}

/// Arguments of `docker create`. Takes no secret, so none can end up here.
pub fn create_args(spec: &ContainerSpec) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "create",
        "--interactive",
        "--rm",
        "--init",
        "--pull=never",
        "--read-only",
        // Engines default to noexec, but build tools run what they write in /tmp.
        "--tmpfs=/tmp:rw,exec,nosuid,nodev,size=512m,mode=1777",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--pids-limit=512",
        "--workdir=/work/source",
        "--env=HOME=/work/home",
        "--entrypoint=bash",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(format!("--name={}", spec.name).into());
    args.push(format!("--label=com.gitfacet.runner.job={}", spec.job_id).into());
    // Same owner inside and outside: the job can write without capabilities, the runner can clean up.
    if spec.rootless_docker {
        // Rootless Docker maps container 0:0 to the runner's own unprivileged user, which owns the
        // 0700 job directory, and every other id to a subordinate one that cannot open it. This is
        // not root on the host, and the flags above still leave the job without any capability.
        args.push("--user=0:0".into());
    } else {
        args.push(format!("--user={}:{}", spec.uid, spec.gid).into());
    }
    if spec.podman && spec.uid != 0 {
        args.push("--userns=keep-id".into());
    }
    let mut volume = OsString::from("--volume=");
    volume.push(spec.work);
    volume.push(":/work:rw,Z");
    args.push(volume);
    args.push(spec.image.into());
    args.push("-c".into());
    args.push(PRELUDE.into());
    args
}

/// Removes the container on every exit path, including errors and panics.
struct Container<'a> {
    engine: &'a str,
    name: &'a str,
}

impl Drop for Container<'_> {
    fn drop(&mut self) {
        let mut last = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            match Command::new(self.engine)
                .args(["rm", "--force", "--volumes", self.name])
                .stdin(Stdio::null())
                .output()
            {
                Ok(output) => {
                    last = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    // `--rm` may have removed it already, or be doing so.
                    let lower = last.to_ascii_lowercase();
                    if output.status.success()
                        || lower.contains("no such container")
                        || lower.contains("already in progress")
                    {
                        return;
                    }
                }
                Err(e) => last = e.to_string(),
            }
        }
        eprintln!(
            "gfct-runner: could not remove container {}: {last}",
            self.name
        );
    }
}

impl Executor {
    pub fn engine(self) -> Option<&'static str> {
        match self {
            Self::Docker => Some("docker"),
            Self::Podman => Some("podman"),
            Self::SandboxShell => None,
        }
    }

    /// Fails before any job is claimed when a required tool is missing.
    pub fn preflight(self) -> Result<()> {
        let check = |program: &str, args: &[&str]| -> Result<()> {
            let output = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .output()
                .with_context(|| format!("cannot run {program}"))?;
            if !output.status.success() {
                bail!(
                    "{program} is not usable: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
            }
            Ok(())
        };
        check("git", &["--version"])?;
        match self.engine() {
            // `version` also contacts the daemon.
            Some(engine) => check(engine, &["version"]),
            None => check("bash", &["--version"]),
        }
    }

    /// Whether jobs go to a rootless Docker daemon, which changes the meaning of container user ids.
    /// Anything but a clear yes counts as no. Podman has `--userns=keep-id` instead.
    pub fn rootless_docker(self) -> bool {
        self == Self::Docker
            && Command::new("docker")
                .args([
                    "info",
                    "--format",
                    "{{range .SecurityOptions}}{{println .}}{{end}}",
                ])
                .stdin(Stdio::null())
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && has_rootless_option(&String::from_utf8_lossy(&output.stdout))
                })
    }
}

/// Finds `name=rootless` in Docker's security options: one per line, each a comma-separated list
/// such as `name=seccomp,profile=builtin`.
fn has_rootless_option(security_options: &str) -> bool {
    security_options
        .lines()
        .flat_map(|line| line.split(','))
        .any(|entry| entry.trim() == "name=rootless")
}

/// Makes the image available locally, separately from the job so that its time is not charged.
pub fn ensure_image(
    engine: &str,
    image: &str,
    log: &Log,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Outcome> {
    let present = Command::new(engine)
        .args(["image", "inspect", image])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success();
    if present {
        return Ok(Outcome::Exited(0));
    }
    let mut pull = Command::new(engine);
    pull.args(["pull", "--quiet", image]);
    let output = Log::new(Redactor::new([], 65_536));
    let outcome = process::run(pull, None, &output, deadline, cancel)?;
    if outcome != Outcome::Exited(0) {
        log.write(output.finish().as_bytes());
    }
    Ok(outcome)
}

pub fn run_container(
    engine: &str,
    spec: &ContainerSpec,
    env: &[EnvVar],
    timeout: Duration,
    log: &Log,
    cancel: &AtomicBool,
) -> Result<Outcome> {
    ensure!(
        !spec.work.as_os_str().to_string_lossy().contains(':'),
        "the work directory path must not contain ':'"
    );
    let _container = Container {
        engine,
        name: spec.name,
    };
    // `create` then `start`: once created, the container has a name that removal can rely on.
    let created = Command::new(engine)
        .args(create_args(spec))
        .stdin(Stdio::null())
        .output()?;
    if !created.status.success() {
        log.write(&created.stderr);
        bail!("{engine} could not create the job container");
    }
    let mut start = Command::new(engine);
    start.args(["start", "--attach", "--interactive", spec.name]);
    Ok(process::run(
        start,
        Some(encode_env(env)),
        log,
        Instant::now() + timeout,
        cancel,
    )?)
}

/// Command of the `sandbox-shell` executor: nothing from this process's environment but `PATH`.
pub fn shell_command(work: &Path, env: &[EnvVar]) -> Command {
    use std::os::unix::ffi::OsStrExt;
    let path = std::env::var_os("PATH")
        .unwrap_or_else(|| "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into());
    let mut command = Command::new("bash");
    command
        .args(["--noprofile", "--norc", "-euo", "pipefail"])
        .arg(work.join("commands.sh"))
        .current_dir(work.join("source"))
        .env_clear()
        // Temporary files land in the job directory, so they are removed with it.
        .env("TMPDIR", work.join("tmp"));
    for (name, value) in env {
        command.env(name, std::ffi::OsStr::from_bytes(value));
    }
    command.env("PATH", path).env("HOME", work.join("home"));
    command
}

/// Private per-job directory, removed on every exit path.
pub struct JobDir(PathBuf);

impl JobDir {
    pub fn create(parent: &Path) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::Builder::new()
            .prefix("gfct-job-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .with_context(|| format!("cannot create a job directory in {}", parent.display()))?
            .keep();
        let dir = Self(root);
        for name in ["home", "tmp"] {
            std::fs::create_dir(dir.0.join(name))?;
        }
        Ok(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for JobDir {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.0).is_err() {
            // Read-only directories (a Go module cache, for example) block removal.
            make_removable(&self.0);
            if let Err(e) = std::fs::remove_dir_all(&self.0) {
                eprintln!("gfct-runner: could not remove {}: {e}", self.0.display());
            }
        }
    }
}

fn make_removable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // `file_type` does not follow symbolic links.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            make_removable(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(podman: bool, uid: u32) -> Vec<String> {
        args(podman, false, uid)
    }

    fn args(podman: bool, rootless_docker: bool, uid: u32) -> Vec<String> {
        create_args(&ContainerSpec {
            name: "gfct-job",
            job_id: "01JOB",
            image: "ubuntu:24.04",
            work: Path::new("/var/lib/gfct/job"),
            uid,
            gid: 1000,
            podman,
            rootless_docker,
        })
        .into_iter()
        .map(|a| a.into_string().unwrap())
        .collect()
    }

    #[test]
    fn containers_are_hardened() {
        let args = spec(false, 1000);
        for flag in [
            "--rm",
            "--init",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=512",
            "--tmpfs=/tmp:rw,exec,nosuid,nodev,size=512m,mode=1777",
            "--user=1000:1000",
            "--volume=/var/lib/gfct/job:/work:rw,Z",
        ] {
            assert!(args.iter().any(|a| a == flag), "missing {flag}");
        }
        let image = args.iter().position(|a| a == "ubuntu:24.04").unwrap();
        assert_eq!(args[image + 1], "-c");
        assert_eq!(args.len(), image + 3);
        for forbidden in [
            "--privileged",
            "--network=host",
            "--env-file",
            "docker.sock",
        ] {
            assert!(!args.iter().any(|a| a.contains(forbidden)), "{forbidden}");
        }
    }

    #[test]
    fn rootless_podman_keeps_the_runner_user() {
        assert!(spec(true, 1000).contains(&"--userns=keep-id".to_owned()));
        assert!(!spec(true, 0).contains(&"--userns=keep-id".to_owned()));
        assert!(!spec(false, 1000).contains(&"--userns=keep-id".to_owned()));
    }

    #[test]
    fn rootless_docker_only_changes_the_container_user() {
        let rootful = args(false, false, 1000);
        let rootless = args(false, true, 1000);
        assert!(rootful.contains(&"--user=1000:1000".to_owned()));
        assert!(!rootless.iter().any(|a| a.starts_with("--userns")));
        // Every other argument, hardening flags included, is the same and in the same place.
        let expected: Vec<String> = rootful
            .into_iter()
            .map(|a| a.replace("--user=1000:1000", "--user=0:0"))
            .collect();
        assert_eq!(rootless, expected);
    }

    #[test]
    fn rootless_option_is_matched_exactly() {
        for options in [
            "name=rootless",
            "name=seccomp,profile=builtin\nname=rootless\nname=cgroupns\n\n",
            "name=seccomp,name=rootless,profile=builtin\n",
            "name=apparmor\r\nname=rootless\r\n",
        ] {
            assert!(has_rootless_option(options), "{options:?}");
        }
        for options in [
            "",
            "\n",
            "name=apparmor\nname=seccomp,profile=builtin\nname=cgroupns\n",
            "name=rootless-other",
            "foo=name=rootless",
            "name=seccomp,profile=rootless",
            "rootless",
        ] {
            assert!(!has_rootless_option(options), "{options:?}");
        }
    }

    #[test]
    fn prelude_delivers_multiline_values_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("commands.sh");
        std::fs::write(&script, "printf '<%s>' \"$KEY\" \"$OTHER\"; echo err >&2").unwrap();
        let prelude = PRELUDE.replace("/work/commands.sh", script.to_str().unwrap());
        let value = |v: &str| Zeroizing::new(v.as_bytes().to_vec());
        let env = [
            ("KEY".to_owned(), value("a=b\n $(id) `id` \"'\\\n\n")),
            ("OTHER".to_owned(), value("")),
        ];
        let mut child = Command::new("bash")
            .args(["-c", &prelude])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // stdin stays open: the empty record alone must end the handoff.
        let mut stdin = child.stdin.take().unwrap();
        std::io::Write::write_all(&mut stdin, &encode_env(&env)).unwrap();
        let output = child.wait_with_output().unwrap();
        drop(stdin);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "<a=b\n $(id) `id` \"'\\\n\n><>err\n"
        );
    }

    #[test]
    fn job_directory_is_private_and_removed_even_when_read_only() {
        use std::os::unix::fs::PermissionsExt;
        let parent = tempfile::tempdir().unwrap();
        let dir = JobDir::create(parent.path()).unwrap();
        let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let locked = dir.path().join("home/locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("file"), "x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        drop(dir);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
    }
}
