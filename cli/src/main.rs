//! `gfct`: GitFacet CLI.
//!
//! `gfct auth login --url <gateway>` authenticates via OIDC (authorization code + PKCE,
//! loopback callback on 127.0.0.1), saves the identity token for that gateway origin only,
//! and configures `gfct` as git's credential helper for that host (similar to `gh auth login`).
//! `gfct auth git-credential` is invoked by git, not manually.

mod auth_status;
mod client_credentials;
mod clone;
mod credential;
mod gitcmd;
mod login;
mod pr;
mod secret;
mod store;
mod sync;
mod tags;
mod validate;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use sync::{guard, quarantine, setup, status};

#[derive(Parser)]
#[command(name = "gfct", version, about = "GitFacet CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create, review and merge GitFacet pull requests.
    Pr(pr::Args),
    /// Authenticate with a GitFacet gateway.
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// Validate permission files in a repository tree.
    Validate(validate::ValidateArgs),
    /// Manage write-only CI secrets.
    Secret(secret::Args),
    /// Safely synchronize GitFacet branches and recover local work.
    Sync(sync::SyncArgs),
    /// Install the GitFacet pre-rebase guard in this checkout.
    Setup {
        /// Replace an existing hook or install into a custom hooks directory.
        #[arg(long)]
        force: bool,
    },
    /// Clone a repository and install its pre-rebase guard.
    Clone(clone::CloneArgs),
    /// Inspect local changes, branch sync states and recovery options.
    Status(status::StatusArgs),
    /// List the tags you can see.
    Tag {
        #[command(subcommand)]
        command: tags::TagCommand,
    },
    /// Inspect or discard quarantined work.
    Quarantine {
        #[command(subcommand)]
        command: quarantine::QuarantineCommand,
    },
    #[command(hide = true)]
    Internal {
        #[command(subcommand)]
        command: InternalCommand,
    },
}

#[derive(Subcommand)]
enum InternalCommand {
    PreRebaseGuard {
        #[arg(allow_hyphen_values = true)]
        upstream: Option<String>,
        #[arg(allow_hyphen_values = true)]
        branch: Option<String>,
    },
}

#[derive(Subcommand)]
enum AuthCommand {
    /// Log in to a gateway via OIDC and configure git for its origin.
    Login(login::LoginArgs),
    /// Show stored identities and token status.
    #[command(visible_alias = "status")]
    Whoami(auth_status::WhoamiArgs),
    /// Switch the active profile.
    Switch(auth_status::SwitchArgs),
    /// Remove one or all stored identities.
    Logout(auth_status::LogoutArgs),
    /// Git credential helper (invoked by git: get, store, erase).
    #[command(name = "git-credential", hide = true)]
    GitCredential {
        /// Operation requested by git.
        operation: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Pr(args) => pr::run(args),
        Command::Sync(args) => sync::run(args),
        Command::Validate(args) => validate::run(args),
        Command::Secret(args) => secret::run(args),
        Command::Setup { force } => {
            setup::run(std::path::Path::new("."), force).map(|_| ExitCode::SUCCESS)
        }
        Command::Clone(args) => clone::run(args),
        Command::Status(args) => status::run(args).map(|_| ExitCode::SUCCESS),
        Command::Tag { command } => tags::run(command).map(|_| ExitCode::SUCCESS),
        Command::Quarantine { command } => quarantine::run(command).map(|_| ExitCode::SUCCESS),
        Command::Internal {
            command: InternalCommand::PreRebaseGuard { upstream, branch },
        } => return guard::run(upstream.as_deref(), branch.as_deref()),
        Command::Auth { command } => match command {
            AuthCommand::Login(args) => login::run(args),
            AuthCommand::Whoami(args) => auth_status::whoami(args),
            AuthCommand::Switch(args) => auth_status::switch(args),
            AuthCommand::Logout(args) => auth_status::logout(args),
            AuthCommand::GitCredential { operation } => credential::run(&operation),
        }
        .map(|_| ExitCode::SUCCESS),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("gfct: {e:#}");
            ExitCode::FAILURE
        }
    }
}
