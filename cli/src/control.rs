//! `gfct workspace`, `gfct invitation` and `gfct admin`: thin commands over the control-plane API
//! (see `api`). The server decides what the caller may do; nothing is checked twice here.

use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{json, Value};

use crate::api::{finish, text, texts, ApiArgs, Session};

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

#[derive(Args)]
pub struct AdminArgs {
    #[command(flatten)]
    api: ApiArgs,
    #[command(subcommand)]
    command: AdminCommand,
}

#[derive(Subcommand)]
enum AdminCommand {
    /// List the accounts waiting for approval, newest first.
    ///
    /// They signed up on their own and cannot create a workspace yet. Approve one with
    /// `gfct admin enrollment create --email <email>`.
    Pending,
    /// Manage enrollments: each lets one person create one workspace.
    Enrollment {
        #[command(subcommand)]
        command: EnrollmentCommand,
    },
    /// Inspect every workspace.
    Workspace {
        #[command(subcommand)]
        command: AdminWorkspaceCommand,
    },
}

#[derive(Subcommand)]
enum EnrollmentCommand {
    /// List enrollments, newest first.
    List,
    /// Enroll someone, or approve an account of `gfct admin pending`, and email them the link.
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
enum AdminWorkspaceCommand {
    /// List every workspace, newest first.
    List,
}

pub fn call(api: &ApiArgs, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
    Session::open(api)?.call(method, path, body.as_ref())
}

/// `org:admin` -> `admin`; the owner is an admin who cannot be demoted.
pub fn role(item: &Value) -> String {
    if item["owner"] == true {
        return "owner".into();
    }
    text(item, "role").trim_start_matches("org:").to_string()
}

/// Day of an ISO date.
pub fn day(item: &Value, key: &str) -> String {
    text(item, key).chars().take(10).collect()
}

pub fn each(value: &Value, key: &str, empty: &str, line: impl Fn(&Value) -> String) {
    let items = value[key].as_array().map(Vec::as_slice).unwrap_or_default();
    if items.is_empty() {
        println!("{empty}");
    }
    for item in items {
        println!("{}", line(item));
    }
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

pub fn admin(args: AdminArgs) -> Result<ExitCode> {
    let api = &args.api;
    let print_link = |value: &Value| {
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
    };
    match args.command {
        AdminCommand::Pending => finish(
            api.json,
            call(api, Method::GET, "/admin/pending-users", None),
            |value| {
                each(value, "users", "No account is waiting for approval.", |u| {
                    let name = Some(text(u, "name")).filter(|n| !n.is_empty());
                    format!(
                        "{}  {}  signed up {}",
                        text(u, "email"),
                        name.as_deref().unwrap_or("-"),
                        day(u, "created_at")
                    )
                })
            },
        ),
        AdminCommand::Workspace {
            command: AdminWorkspaceCommand::List,
        } => finish(
            api.json,
            call(api, Method::GET, "/admin/workspaces", None),
            |value| {
                each(value, "workspaces", "No workspace yet.", |w| {
                    format!(
                        "{}  {}  members: {}  owners: {}",
                        text(w, "slug"),
                        text(w, "name"),
                        w["members"],
                        texts(w, "owners").join(", ")
                    )
                })
            },
        ),
        AdminCommand::Enrollment { command } => match command {
            EnrollmentCommand::List => finish(
                api.json,
                call(api, Method::GET, "/admin/enrollments", None),
                |value| {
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
                },
            ),
            EnrollmentCommand::Create {
                email,
                note,
                no_email,
            } => {
                let mut body = json!({ "email": email, "notify": !no_email });
                if let Some(note) = note {
                    body["note"] = json!(note);
                }
                finish(
                    api.json,
                    call(api, Method::POST, "/admin/enrollments", Some(body)),
                    print_link,
                )
            }
            EnrollmentCommand::Resend { id } => {
                let path = format!("/admin/enrollments/{}/resend", urlencoding::encode(&id));
                finish(api.json, call(api, Method::POST, &path, None), print_link)
            }
            EnrollmentCommand::Revoke { id } => {
                let path = format!("/admin/enrollments/{}", urlencoding::encode(&id));
                finish(api.json, call(api, Method::DELETE, &path, None), |_| {
                    println!("Enrollment revoked.")
                })
            }
        },
    }
}
