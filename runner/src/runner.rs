//! Registration, and the pull-only loop: poll, claim, run, report.
use anyhow::{bail, ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use crate::config::{self, Config, Keys, PrivateFile};
use crate::executor::Executor;
use crate::job::{self, JobOptions};
use crate::policy;
use crate::protocol::{ApiError, Capabilities, Claim, Client, Conclusion, Offer, RegisterRequest};

const MAX_BACKOFF: Duration = Duration::from_secs(60);
const CLAIM_ATTEMPTS: u32 = 3;
const CALLBACK_ATTEMPTS: u32 = 6;

pub struct RegisterOptions {
    pub url: String,
    pub name: String,
    pub ephemeral: bool,
    pub labels: Vec<String>,
    /// X25519 key shared by the pool. Without it, the runner makes its own.
    pub encryption_key_file: Option<PathBuf>,
    pub allow_insecure_http: bool,
}

pub fn register(path: &Path, token: &str, options: RegisterOptions) -> Result<Config> {
    let url = policy::check_url(&options.url, options.allow_insecure_http)?;
    ensure!(
        url.path() == "/" && url.query().is_none() && url.fragment().is_none(),
        "the URL must be the GitFacet origin only, such as https://gitfacet.com"
    );
    ensure!(!token.is_empty(), "the registration token is empty");
    ensure!(!options.name.trim().is_empty(), "the runner name is empty");
    let pool_key = options
        .encryption_key_file
        .as_deref()
        .map(config::load_pool_key)
        .transpose()?;
    let file = PrivateFile::create(path)?;
    let keys = Keys::generate(pool_key)?;
    let registration = Client::new(url.clone())?
        .register(&RegisterRequest {
            registration_token: token,
            name: &options.name,
            ephemeral: options.ephemeral,
            signing_public_key_b64: keys.signing_public_b64(),
            encryption_public_key_b64: keys.encryption_public_b64(),
            labels: &options.labels,
        })
        .context("registration failed")?;
    let config = Config::new(
        url.origin().ascii_serialization(),
        options,
        registration,
        &keys,
    );
    file.save(&Zeroizing::new(serde_json::to_vec_pretty(&config)?))?;
    Ok(config)
}

pub struct RunOptions {
    /// Exit after one job.
    pub once: bool,
    pub executor: Executor,
    pub default_image: String,
    pub work_dir: PathBuf,
    /// Exit when no job arrived for this long.
    pub poll_timeout: Option<Duration>,
}

pub fn run(path: &Path, options: RunOptions, cancel: &AtomicBool) -> Result<()> {
    let config = Config::load(path)?;
    let url = policy::check_url(&config.url, config.allow_insecure_http)?;
    policy::check_image(&options.default_image)?;
    // The job shell runs as the runner's own user: it could read a long-lived identity on disk and
    // impersonate the runner after the job.
    ensure!(
        options.executor != Executor::SandboxShell || config.ephemeral,
        "the sandbox-shell executor requires a runner registered with --ephemeral"
    );
    let work_dir = options
        .work_dir
        .canonicalize()
        .with_context(|| format!("work directory {}", options.work_dir.display()))?;
    options.executor.preflight()?;
    hide_process_memory();

    let keys = config.keys()?;
    let client = Client::new(url)?;
    let once = options.once || config.ephemeral;
    let capabilities = Capabilities {
        docker: options.executor.engine().is_some(),
        arch: std::env::consts::ARCH,
        // Containers are Linux whatever the host.
        os: if options.executor.engine().is_some() {
            "linux"
        } else {
            std::env::consts::OS
        },
    };
    let job_options = JobOptions {
        executor: options.executor,
        rootless_docker: options.executor.rootless_docker(),
        default_image: options.default_image,
        work_dir,
        allow_insecure_http: config.allow_insecure_http,
        minute: Duration::from_secs(60),
    };
    let interval = Duration::from_millis(config.poll_interval_ms.clamp(100, 60_000));
    eprintln!("gfct-runner: {} is waiting for jobs", config.runner_id);

    let mut idle_since = Instant::now();
    let mut failures = 0;
    while !cancel.load(Ordering::Relaxed) {
        let wait = match client.poll(&config.runner_id, &keys.signing, &capabilities) {
            Ok(None) => {
                failures = 0;
                interval
            }
            Ok(Some(offer)) => {
                failures = 0;
                if let Some(claim) = claim(&client, &config, &keys, &offer, cancel) {
                    let reported = process(
                        &client,
                        &config,
                        path,
                        &keys,
                        &offer,
                        claim,
                        &job_options,
                        cancel,
                    );
                    if once {
                        return reported;
                    }
                    if let Err(e) = reported {
                        eprintln!("gfct-runner: job {}: {e:#}", offer.job_id);
                    }
                    idle_since = Instant::now();
                    continue;
                }
                interval
            }
            Err(ApiError::Transient(reason)) => {
                let wait = backoff(interval, failures);
                failures += 1;
                eprintln!("gfct-runner: poll: {reason}, next attempt in {wait:.1?}");
                wait
            }
            Err(error) => {
                bail!("poll {error}. Check that the runner is still registered and that this machine's clock is right")
            }
        };
        let mut wait = jitter(wait);
        if let Some(limit) = options.poll_timeout {
            let left = limit.saturating_sub(idle_since.elapsed());
            if left.is_zero() {
                if failures > 0 {
                    bail!("GitFacet could not be reached before the poll timeout");
                }
                eprintln!("gfct-runner: no job before the poll timeout");
                return Ok(());
            }
            wait = wait.min(left);
        }
        sleep(wait, cancel);
    }
    Ok(())
}

fn claim(
    client: &Client,
    config: &Config,
    keys: &Keys,
    offer: &Offer,
    cancel: &AtomicBool,
) -> Option<Claim> {
    for attempt in 0..CLAIM_ATTEMPTS {
        match client.claim(&config.runner_id, &keys.signing, offer) {
            Ok(claim) => return Some(claim),
            Err(error) => {
                eprintln!("gfct-runner: claim of job {}: {error}", offer.job_id);
                if !matches!(error, ApiError::Transient(_)) || cancel.load(Ordering::Relaxed) {
                    return None;
                }
            }
        }
        sleep(backoff(Duration::from_secs(1), attempt), cancel);
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn process(
    client: &Client,
    config: &Config,
    path: &Path,
    keys: &Keys,
    offer: &Offer,
    claim: Claim,
    options: &JobOptions,
    cancel: &AtomicBool,
) -> Result<()> {
    let callback_url = policy::check_url(&claim.callback_url, config.allow_insecure_http)
        .context("callback_url")?;
    eprintln!("gfct-runner: running job {}", offer.job_id);
    // A single-use identity is spent by the claim. Remove it before untrusted commands start.
    let spent = if config.ephemeral {
        std::fs::remove_file(path)
    } else {
        Ok(())
    };
    let (conclusion, logs) = match spent {
        Ok(()) => job::run(&offer.job_id, &claim, &keys.encryption, options, cancel),
        Err(e) => (
            Conclusion::Failure,
            format!("gfct-runner: could not remove the single-use runner identity: {e}\n"),
        ),
    };
    eprintln!("gfct-runner: job {} finished: {conclusion:?}", offer.job_id);
    for attempt in 1.. {
        match client.callback(&callback_url, &claim.callback_token, conclusion, &logs) {
            Ok(()) => break,
            Err(ApiError::Transient(reason)) if attempt < CALLBACK_ATTEMPTS => {
                eprintln!("gfct-runner: callback: {reason}, retrying");
                // Not interruptible: a stopping runner must still report `cancelled`.
                std::thread::sleep(backoff(Duration::from_millis(500), attempt - 1));
            }
            Err(error) => bail!("the conclusion could not be reported: {error}"),
        }
    }
    Ok(())
}

fn backoff(base: Duration, failures: u32) -> Duration {
    base.saturating_mul(1 << failures.min(10)).min(MAX_BACKOFF)
}

/// Spreads a fleet of runners: 80% to 120% of the delay.
fn jitter(delay: Duration) -> Duration {
    let mut byte = [128u8];
    let _ = getrandom::fill(&mut byte);
    delay.mul_f64(0.8 + 0.4 * f64::from(byte[0]) / 255.0)
}

fn sleep(delay: Duration, cancel: &AtomicBool) {
    let end = Instant::now() + delay;
    while !cancel.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// A sandbox-shell job has the runner's uid. On Linux, stop it from reading the tokens in this
/// process through ptrace, /proc/<pid>/mem or /proc/<pid>/environ.
fn hide_process_memory() {
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscall with constant arguments.
    unsafe {
        let zero: libc::c_ulong = 0;
        libc::prctl(libc::PR_SET_DUMPABLE, zero, zero, zero, zero);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_bounded_and_jitter_stays_close() {
        let second = Duration::from_secs(1);
        assert_eq!(backoff(second, 0), second);
        assert_eq!(backoff(second, 3), second * 8);
        assert_eq!(backoff(second, u32::MAX), MAX_BACKOFF);
        for _ in 0..100 {
            let delay = jitter(second);
            assert!(delay >= second.mul_f64(0.79) && delay <= second.mul_f64(1.21));
        }
    }
}
