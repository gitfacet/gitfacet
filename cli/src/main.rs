//! `gfct`: GitFacet CLI.
//!
//! `gfct auth login --url <gateway>` authenticates via OIDC (authorization code + PKCE,
//! loopback callback on 127.0.0.1), saves the identity token for that gateway origin only,
//! and configures `gfct` as git's credential helper for that host (similar to `gh auth login`).
//! `gfct auth git-credential` is invoked by git, not manually.

mod auth_status;
mod client_credentials;
mod credential;
mod login;
mod store;
mod sync;
mod validate;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "gfct", version, about = "GitFacet CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Authenticate with a GitFacet gateway.
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// Validate permission files in a repository tree.
    Validate(validate::ValidateArgs),
    /// Safely synchronize a tracked GitFacet branch and recover local work.
    Sync(sync::SyncArgs),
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
        Command::Sync(args) => {
            return match sync::run(args) {
                Ok(code) => code,
                Err(e) => {
                    eprintln!("gfct: {e:#}");
                    ExitCode::from(1)
                }
            }
        }
        Command::Validate(args) => {
            return match validate::run(args) {
                Ok(code) => code,
                Err(e) => {
                    eprintln!("gfct: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Auth { command } => match command {
            AuthCommand::Login(args) => login::run(args),
            AuthCommand::Whoami(args) => auth_status::whoami(args),
            AuthCommand::Switch(args) => auth_status::switch(args),
            AuthCommand::Logout(args) => auth_status::logout(args),
            AuthCommand::GitCredential { operation } => credential::run(&operation),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gfct: {e:#}");
            ExitCode::FAILURE
        }
    }
}
