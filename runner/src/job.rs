//! One job, from a claim to a conclusion and a scrubbed log.
use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use crate::executor::{self, ContainerSpec, Executor, JobDir};
use crate::policy::{self, EnvVar, JobSpec};
use crate::process::{self, Log, Outcome};
use crate::protocol::{random_hex, Claim, Conclusion};
use crate::redact::{Redactor, LOG_LIMIT};

/// Clone and image pull. The control plane gives up on a job `timeout_minutes` + 5 minutes after the
/// claim, so preparation must leave room for the callback.
const PREPARATION: Duration = Duration::from_secs(4 * 60);

pub struct JobOptions {
    pub executor: Executor,
    /// Result of [`Executor::rootless_docker`], looked up once for all jobs.
    pub rootless_docker: bool,
    pub default_image: String,
    pub work_dir: PathBuf,
    pub allow_insecure_http: bool,
    /// Length of one `timeout_minutes` unit. Only tests shorten it.
    pub minute: Duration,
}

pub fn run(
    job_id: &str,
    claim: &Claim,
    key: &crypto_box::SecretKey,
    options: &JobOptions,
    cancel: &AtomicBool,
) -> (Conclusion, String) {
    let basic = Zeroizing::new(STANDARD.encode(format!("gfct:{}", *claim.token)));
    let secrets = policy::unseal_secrets(key, &claim.allowlist_json, &claim.sealed_secrets);
    let masks = [
        claim.token.as_bytes(),
        basic.as_bytes(),
        claim.callback_token.as_bytes(),
        claim.id_token.as_bytes(),
    ];
    let values = secrets.iter().flatten().map(|(_, value)| value.as_slice());
    let log = Log::new(Redactor::new(masks.into_iter().chain(values), LOG_LIMIT));

    let result = secrets.and_then(|secrets| {
        for name in &claim.allowlist_json {
            if !claim.sealed_secrets.contains_key(name) {
                log.note(&format!(
                    "secret {name} is declared but has no value for this runner"
                ));
            }
        }
        execute(job_id, claim, &secrets, &basic, options, &log, cancel)
    });
    let conclusion = match result {
        Ok(Outcome::Exited(0)) => Conclusion::Success,
        Ok(Outcome::Exited(_)) => Conclusion::Failure,
        Ok(Outcome::TimedOut) => {
            log.note("the job timed out");
            Conclusion::TimedOut
        }
        Ok(Outcome::Cancelled) => {
            log.note("the runner is shutting down");
            Conclusion::Cancelled
        }
        Err(error) => {
            log.note(&format!("{error:#}"));
            Conclusion::Failure
        }
    };
    (conclusion, log.finish())
}

fn execute(
    job_id: &str,
    claim: &Claim,
    secrets: &[EnvVar],
    basic: &str,
    options: &JobOptions,
    log: &Log,
    cancel: &AtomicBool,
) -> Result<Outcome> {
    let spec = policy::validate(claim, secrets, options.allow_insecure_http)?;
    let ready_by = Instant::now() + PREPARATION;
    let dir = JobDir::create(&options.work_dir)?;
    match clone(dir.path(), &spec, basic, log, ready_by, cancel)? {
        Outcome::Exited(0) => {}
        Outcome::Exited(_) => {
            log.note("could not fetch the source");
            return Ok(Outcome::Exited(1));
        }
        stopped => return Ok(stopped),
    }
    std::fs::write(dir.path().join("commands.sh"), &spec.commands)?;
    let timeout = options.minute * spec.timeout_minutes;

    let Some(engine) = options.executor.engine() else {
        if spec.image.is_some() {
            log.note("the sandbox-shell executor ignores the job image");
        }
        let command = executor::shell_command(dir.path(), &spec.env);
        return process::run(command, None, log, Instant::now() + timeout, cancel)
            .context("cannot start the job shell");
    };
    let image = spec.image.as_deref().unwrap_or(&options.default_image);
    match executor::ensure_image(engine, image, log, ready_by, cancel)? {
        Outcome::Exited(0) => {}
        Outcome::Exited(_) => {
            log.note(&format!("could not pull image {image}"));
            return Ok(Outcome::Exited(1));
        }
        stopped => return Ok(stopped),
    }
    let name = format!("gfct-{}", random_hex::<12>()?);
    // SAFETY: these calls have no preconditions and cannot fail.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let container = ContainerSpec {
        name: &name,
        job_id,
        image,
        work: dir.path(),
        uid,
        gid,
        podman: options.executor == Executor::Podman,
        rootless_docker: options.rootless_docker,
    };
    executor::run_container(engine, &container, &spec.env, timeout, log, cancel)
}

/// Host settings that git may need to reach the gateway. They are not passed to the job.
const GIT_NETWORK_ENV: &[&str] = &[
    "HTTPS_PROXY",
    "https_proxy",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "GIT_SSL_CAINFO",
];

/// Git without user or system configuration, hooks, prompts or credential helpers.
fn git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir.join("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https:http");
    for name in std::iter::once(&"PATH").chain(GIT_NETWORK_ENV) {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// Shallow fetch of the view the single-use token gives access to. The gateway pins its HEAD to the
/// claimed revision. A filtered commit can have another id than `head_sha`, so ids are not compared.
fn clone(
    dir: &Path,
    spec: &JobSpec,
    basic: &str,
    log: &Log,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Outcome> {
    let mut init = git(dir);
    init.args(["init", "--quiet", "--template=", "source"]);
    let mut fetch = git(dir);
    fetch
        .args(["-C", "source", "fetch", "--quiet", "--no-tags", "--depth=1"])
        .args([spec.clone_url.as_str(), "HEAD"])
        // In the environment, not in argv: other users of the machine can read command lines.
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "http.extraHeader")
        .env(
            "GIT_CONFIG_VALUE_0",
            format!("Authorization: Basic {basic}"),
        )
        .env("GIT_CONFIG_KEY_1", "http.followRedirects")
        .env("GIT_CONFIG_VALUE_1", "false");
    let mut checkout = git(dir);
    checkout.args([
        "-C",
        "source",
        "checkout",
        "--quiet",
        "--detach",
        "FETCH_HEAD",
    ]);
    for command in [init, fetch, checkout] {
        match process::run(command, None, log, deadline, cancel).context("cannot run git")? {
            Outcome::Exited(0) => {}
            other => return Ok(other),
        }
    }
    Ok(Outcome::Exited(0))
}
