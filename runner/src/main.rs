use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use gfct_runner::executor::Executor;
use gfct_runner::{config, runner};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(
    name = "gfct-runner",
    version,
    about = "Self-hosted CI runner for GitFacet"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Register this machine in a runner pool and store its identity.
    Register(Register),
    /// Create the encryption key shared by the runners of a pool, and print its public half.
    KeygenEncryption(KeygenEncryption),
    /// Wait for jobs and run them. Only makes outgoing HTTPS requests.
    Run(Run),
}

#[derive(Args)]
struct Register {
    /// GitFacet origin, such as https://gitfacet.com.
    #[arg(long)]
    url: String,
    /// Registration token. Prefer the environment variable: command lines are visible to other users.
    #[arg(long, env = "GFCT_RUNNER_TOKEN", hide_env_values = true)]
    token: String,
    #[arg(long)]
    name: String,
    /// Single-use runner: it takes one job, then its identity is gone.
    #[arg(long)]
    ephemeral: bool,
    /// Take only the jobs whose `runs_on` labels are all in this list [default: any job of the pool].
    #[arg(long, value_delimiter = ',')]
    labels: Vec<String>,
    /// Private key shared by the pool, made by `keygen-encryption`. Needed by every runner that must
    /// receive secrets when the pool has more than one [default: a new key for this runner].
    #[arg(long)]
    encryption_key_file: Option<PathBuf>,
    /// Identity file [default: $XDG_CONFIG_HOME/gfct-runner/config.json].
    #[arg(long, env = "GFCT_RUNNER_CONFIG")]
    config: Option<PathBuf>,
    /// Allow plain HTTP to a host other than this machine. Local tests only.
    #[arg(long)]
    allow_insecure_http: bool,
}

#[derive(Args)]
struct KeygenEncryption {
    /// New private key file, readable by its owner only. An existing file is never replaced.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct Run {
    /// Identity file [default: $XDG_CONFIG_HOME/gfct-runner/config.json].
    #[arg(long, env = "GFCT_RUNNER_CONFIG")]
    config: Option<PathBuf>,
    /// Exit after one job.
    #[arg(long, visible_alias = "ephemeral")]
    once: bool,
    #[arg(long, value_enum, default_value = "docker")]
    executor: Executor,
    /// Image of the jobs that do not choose one. It must contain bash.
    #[arg(long, default_value = "ubuntu:24.04")]
    default_image: String,
    /// Exit when no job arrived for this many seconds.
    #[arg(long)]
    poll_timeout_secs: Option<u64>,
    /// Parent of the per-job directories. The container engine must be able to mount it
    /// [default: the system temporary directory].
    #[arg(long, env = "GFCT_RUNNER_WORK_DIR")]
    work_dir: Option<PathBuf>,
}

fn path(given: Option<PathBuf>) -> Result<PathBuf> {
    given.map_or_else(config::default_path, Ok)
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Register(args) => register(args),
        Command::KeygenEncryption(args) => {
            config::create_pool_key(&args.out).map(|public_key| println!("{public_key}"))
        }
        Command::Run(args) => run(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gfct-runner: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn register(args: Register) -> Result<()> {
    let token = Zeroizing::new(args.token);
    let path = path(args.config)?;
    let config = runner::register(
        &path,
        token.trim(),
        runner::RegisterOptions {
            url: args.url,
            name: args.name,
            ephemeral: args.ephemeral,
            labels: args.labels.into_iter().filter(|l| !l.is_empty()).collect(),
            encryption_key_file: args.encryption_key_file,
            allow_insecure_http: args.allow_insecure_http,
        },
    )?;
    println!(
        "Registered runner {} in pool {}. Identity stored in {}.",
        config.runner_id,
        config.pool_id,
        path.display()
    );
    Ok(())
}

fn run(args: Run) -> Result<()> {
    let cancel = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        signal_hook::flag::register(signal, cancel.clone()).context("signal handler")?;
    }
    runner::run(
        &path(args.config)?,
        runner::RunOptions {
            once: args.once,
            executor: args.executor,
            default_image: args.default_image,
            work_dir: args.work_dir.unwrap_or_else(std::env::temp_dir),
            poll_timeout: args.poll_timeout_secs.map(Duration::from_secs),
        },
        &cancel,
    )
}
