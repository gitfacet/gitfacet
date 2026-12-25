//! `gfct-admin`: GitFacet's own command line, for its platform admins.
//!
//! Thin commands over the `/admin` routes of the control-plane API. Sign-in, the credential store
//! and the API client are those of `gfct` (see `gitfacet_cli::api`), which also does the signing in.
//! The server decides who is an admin: anyone else gets "not found".

use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use gitfacet_cli::api::{call, day, each, finish, text, texts, ApiArgs};
use reqwest::Method;
use serde_json::{json, Value};

/// Note of an approval that gives none, as with the web app's Approve button.
const APPROVAL_NOTE: &str = "Approved self-signup";

/// Administer GitFacet: approvals, enrollments and workspaces (platform admins only).
///
/// Sign in first with `gfct auth login`: both programs share the same profiles.
#[derive(Parser)]
#[command(name = "gfct-admin", version)]
struct Cli {
    #[command(flatten)]
    api: ApiArgs,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the accounts waiting for approval, newest first.
    ///
    /// They signed up on their own and cannot create a workspace yet. Approve one with
    /// `gfct-admin approve --email <email>`.
    Pending,
    /// Approve an account that signed up on its own, and email it: it may create one workspace.
    Approve {
        #[arg(long)]
        email: String,
        /// Note for other admins.
        #[arg(long, default_value = APPROVAL_NOTE)]
        note: String,
        /// Only print the link.
        #[arg(long)]
        no_email: bool,
    },
    /// Manage enrollments: each lets one person create one workspace.
    Enrollment {
        #[command(subcommand)]
        command: EnrollmentCommand,
    },
    /// Inspect every workspace.
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommand,
    },
}

#[derive(Subcommand)]
enum EnrollmentCommand {
    /// List enrollments, newest first.
    List,
    /// Enroll someone and email them the link.
    Create {
        #[arg(long)]
        email: String,
        /// Note for other admins.
        #[arg(long)]
        note: Option<String>,
        /// Only print the link.
        #[arg(long)]
        no_email: bool,
    },
    /// Email the link again, with a fresh validity period.
    Resend {
        #[arg(allow_hyphen_values = true)]
        id: String,
    },
    /// Cancel an enrollment that has no workspace yet.
    Revoke {
        #[arg(allow_hyphen_values = true)]
        id: String,
    },
}

#[derive(Subcommand)]
enum WorkspaceCommand {
    /// List every workspace, newest first.
    List,
}

fn enroll(api: &ApiArgs, email: String, note: Option<String>, no_email: bool) -> Result<ExitCode> {
    let mut body = json!({ "email": email, "notify": !no_email });
    if let Some(note) = note {
        body["note"] = json!(note);
    }
    let result = call(api, Method::POST, "/admin/enrollments", Some(body));
    finish(api.json, result, print_link)
}

fn print_link(value: &Value) {
    let e = &value["enrollment"];
    println!(
        "Enrolled {} until {}",
        text(e, "email"),
        day(e, "expires_at")
    );
    println!("Link: {}", text(value, "link"));
    if value["emailed"] != true {
        println!("No email was sent: share the link yourself.");
    }
}

fn pending(api: &ApiArgs) -> Result<ExitCode> {
    let result = call(api, Method::GET, "/admin/pending-users", None);
    finish(api.json, result, |value| {
        each(value, "users", "No account is waiting for approval.", |u| {
            let name = Some(text(u, "name")).filter(|n| !n.is_empty());
            format!(
                "{}  {}  signed up {}",
                text(u, "email"),
                name.as_deref().unwrap_or("-"),
                day(u, "created_at")
            )
        })
    })
}

fn enrollment(api: &ApiArgs, command: EnrollmentCommand) -> Result<ExitCode> {
    let path = |id: &str| format!("/admin/enrollments/{}", urlencoding::encode(id));
    match command {
        EnrollmentCommand::List => {
            let result = call(api, Method::GET, "/admin/enrollments", None);
            finish(api.json, result, |value| {
                each(value, "enrollments", "No enrollment yet.", |e| {
                    format!(
                        "{}  {}  {}  expires {}  {}",
                        text(e, "id"),
                        text(e, "email"),
                        text(e, "status"),
                        day(e, "expires_at"),
                        text(e, "note")
                    )
                })
            })
        }
        EnrollmentCommand::Create {
            email,
            note,
            no_email,
        } => enroll(api, email, note, no_email),
        EnrollmentCommand::Resend { id } => {
            let result = call(api, Method::POST, &format!("{}/resend", path(&id)), None);
            finish(api.json, result, print_link)
        }
        EnrollmentCommand::Revoke { id } => {
            let result = call(api, Method::DELETE, &path(&id), None);
            finish(api.json, result, |_| println!("Enrollment revoked."))
        }
    }
}

fn workspaces(api: &ApiArgs) -> Result<ExitCode> {
    let result = call(api, Method::GET, "/admin/workspaces", None);
    finish(api.json, result, |value| {
        each(value, "workspaces", "No workspace yet.", |w| {
            format!(
                "{}  {}  members: {}  owners: {}",
                text(w, "slug"),
                text(w, "name"),
                w["members"],
                texts(w, "owners").join(", ")
            )
        })
    })
}

fn main() -> ExitCode {
    let Cli { api, command } = Cli::parse();
    let result = match command {
        Command::Pending => pending(&api),
        Command::Approve {
            email,
            note,
            no_email,
        } => enroll(&api, email, Some(note), no_email),
        Command::Enrollment { command } => enrollment(&api, command),
        Command::Workspace {
            command: WorkspaceCommand::List,
        } => workspaces(&api),
    };
    result.unwrap_or_else(|e| {
        eprintln!("gfct-admin: {e:#}");
        ExitCode::FAILURE
    })
}
