//! `gfct`: GitFacet CLI.
//!
//! `gfct auth login --url <gateway>` authenticates via OIDC (authorization code + PKCE,
//! loopback callback on 127.0.0.1), saves the identity token for that gateway origin only,
//! and configures `gfct` as git's credential helper for that host (similar to `gh auth login`).
//! `gfct auth git-credential` is invoked by git, not manually.

mod api;
mod auth_status;
mod client_credentials;
mod clone;
mod control;
mod credential;
mod gitcmd;
mod login;
mod ops;
mod otp;
mod pr;
mod runner_cmd;
mod secret;
mod store;
mod sync;
mod tags;
mod team_repo;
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
    /// List, create and update your workspaces.
    Workspace(control::WorkspaceArgs),
    /// List, accept and reject the invitations you received.
    Invitation(control::InvitationArgs),
    /// List, invite and remove the members of a workspace, and change their role.
    Member(team_repo::MemberArgs),
    /// List, create, open and close the repositories of a workspace, and protect their merges.
    Repo(team_repo::RepoArgs),
    /// Enroll clients and list workspaces (GitFacet admins only).
    Admin(control::AdminArgs),
    /// Manage the runner pools of a workspace, their tokens and their runners (workspace admins).
    Runner(runner_cmd::RunnerArgs),
    /// Manage a workspace's outbound webhooks (workspace admins).
    Webhook(ops::WebhookArgs),
    /// Read a workspace's security events (workspace admins).
    AuditLog(ops::AuditLogArgs),
    /// Manage the client secrets of a repository's service accounts.
    ServiceAccount(ops::ServiceAccountArgs),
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
    /// Create an account with a code sent by email, without a browser.
    Signup(otp::SignupArgs),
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
    let done = |result: anyhow::Result<()>| result.map(|_| ExitCode::SUCCESS);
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
        Command::Workspace(args) => control::workspace(args),
        Command::Invitation(args) => control::invitation(args),
        Command::Member(args) => team_repo::member(args),
        Command::Repo(args) => team_repo::repo(args),
        Command::Admin(args) => control::admin(args),
        Command::Runner(args) => runner_cmd::run(args),
        Command::Webhook(args) => ops::webhook(args),
        Command::AuditLog(args) => ops::audit_log(args),
        Command::ServiceAccount(args) => ops::service_account(args),
        Command::Auth { command } => match command {
            AuthCommand::Signup(args) => otp::signup(args),
            AuthCommand::Login(args) if args.otp => otp::login(args),
            AuthCommand::Login(args) => done(login::run(args)),
            AuthCommand::Whoami(args) => done(auth_status::whoami(args)),
            AuthCommand::Switch(args) => done(auth_status::switch(args)),
            AuthCommand::Logout(args) => done(auth_status::logout(args)),
            AuthCommand::GitCredential { operation } => done(credential::run(&operation)),
        },
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("gfct: {e:#}");
            ExitCode::FAILURE
        }
    }
}
