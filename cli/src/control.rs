//! `gfct workspace` and `gfct invitation`: thin commands over the control-plane API (see `api`).
//! The server decides what the caller may do; nothing is checked twice here.

use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{json, Value};

use crate::api::{call, day, each, finish, role, text, ApiArgs};

#[derive(Args)]
pub struct WorkspaceArgs {
    #[command(flatten)]
    api: ApiArgs,
    #[command(subcommand)]
    command: WorkspaceCommand,
}

#[derive(Subcommand)]
enum WorkspaceCommand {
    /// List the workspaces you belong to.
    List,
    /// Check whether a handle is free for a new workspace.
    CheckHandle { slug: String },
    /// Create a workspace. Uses up your enrollment.
    Create {
        /// Name shown to members.
        #[arg(long)]
        name: String,
        /// Handle used in addresses: lowercase letters, digits and hyphens.
        #[arg(long)]
        slug: String,
    },
    /// Change a workspace's name or handle (workspace admins).
    Update {
        /// Current handle.
        slug: String,
        #[arg(long, required_unless_present = "new_slug")]
        name: Option<String>,
        /// New handle. Clone addresses change with it, and the old ones stop working.
        #[arg(long)]
        new_slug: Option<String>,
    },
}

#[derive(Args)]
pub struct InvitationArgs {
    #[command(flatten)]
    api: ApiArgs,
    #[command(subcommand)]
    command: InvitationCommand,
}

#[derive(Subcommand)]
enum InvitationCommand {
    /// List the pending invitations sent to your email.
    List,
    /// Join the workspace.
    Accept {
        #[arg(allow_hyphen_values = true)]
        id: String,
    },
    /// Decline the invitation.
    Reject {
        #[arg(allow_hyphen_values = true)]
        id: String,
    },
}

pub fn workspace(args: WorkspaceArgs) -> Result<ExitCode> {
    let api = &args.api;
    let print_one = |verb: &str, value: &Value| {
        let w = &value["workspace"];
        println!("{verb} {}  {}", text(w, "slug"), text(w, "name"));
    };
    match args.command {
        WorkspaceCommand::List => finish(
            api.json,
            call(api, Method::GET, "/workspaces", None),
            |value| {
                each(value, "workspaces", "You are in no workspace.", |w| {
                    format!("{}  {}  {}", text(w, "slug"), text(w, "name"), role(w))
                })
            },
        ),
        WorkspaceCommand::CheckHandle { slug } => {
            let path = format!(
                "/workspaces/handle-available?slug={}",
                urlencoding::encode(&slug)
            );
            finish(api.json, call(api, Method::GET, &path, None), |value| {
                if value["available"] == true {
                    println!("{slug} is available.");
                } else {
                    let reason = text(value, "reason").replace('_', " ");
                    println!("{slug} is not available ({reason}).");
                }
            })
        }
        WorkspaceCommand::Create { name, slug } => finish(
            api.json,
            call(
                api,
                Method::POST,
                "/workspaces",
                Some(json!({ "name": name, "slug": slug })),
            ),
            |value| print_one("Created", value),
        ),
        WorkspaceCommand::Update {
            slug,
            name,
            new_slug,
        } => {
            let mut body = json!({});
            if let Some(name) = name {
                body["name"] = json!(name);
            }
            if let Some(slug) = new_slug {
                body["slug"] = json!(slug);
            }
            let path = format!("/workspaces/{}", urlencoding::encode(&slug));
            finish(
                api.json,
                call(api, Method::PATCH, &path, Some(body)),
                |value| print_one("Updated", value),
            )
        }
    }
}

pub fn invitation(args: InvitationArgs) -> Result<ExitCode> {
    let api = &args.api;
    let path = |id: &str, verb: &str| format!("/invitations/{}/{verb}", urlencoding::encode(id));
    match args.command {
        InvitationCommand::List => finish(
            api.json,
            call(api, Method::GET, "/invitations", None),
            |value| {
                each(value, "invitations", "No pending invitation.", |i| {
                    format!(
                        "{}  {}  {}  as {}  expires {}",
                        text(i, "id"),
                        text(i, "workspace_slug"),
                        text(i, "workspace_name"),
                        role(i),
                        day(i, "expires_at")
                    )
                })
            },
        ),
        InvitationCommand::Accept { id } => finish(
            api.json,
            call(api, Method::POST, &path(&id, "accept"), None),
            |value| {
                let w = &value["workspace"];
                println!(
                    "Joined {}  {} as {}",
                    text(w, "slug"),
                    text(w, "name"),
                    role(w)
                );
            },
        ),
        InvitationCommand::Reject { id } => finish(
            api.json,
            call(api, Method::POST, &path(&id, "reject"), None),
            |_| println!("Invitation declined."),
        ),
    }
}
