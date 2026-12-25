//! `gfct webhook`, `gfct audit-log` and `gfct service-account`: thin commands over the control-plane
//! API (see `api`), inside one workspace. The server decides what the caller may do.

use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{ArgGroup, Args, Subcommand};
use reqwest::Method;
use serde_json::{json, Value};

use crate::api::{env_value, finish, text, ApiArgs, Session};
use crate::control::{call, day, each};

const WORKSPACE_VAR: &str = "GF_WORKSPACE";

#[derive(Args)]
pub struct Target {
    #[command(flatten)]
    pub api: ApiArgs,
    /// Handle of the workspace (else GF_WORKSPACE).
    #[arg(long, short = 'w', global = true)]
    workspace: Option<String>,
}

impl Target {
    /// Path of `rest` in the workspace. The caller encodes what it puts in `rest`.
    fn path(&self, rest: &str) -> Result<String> {
        let slug = self
            .workspace
            .clone()
            .or_else(|| env_value(WORKSPACE_VAR))
            .with_context(|| {
                format!("which workspace? Add --workspace <handle> or set {WORKSPACE_VAR}")
            })?;
        Ok(format!("/workspaces/{}{rest}", urlencoding::encode(&slug)))
    }

    pub fn call(&self, method: Method, rest: &str, body: Option<Value>) -> Result<Value> {
        call(&self.api, method, &self.path(rest)?, body)
    }
}

#[derive(Args)]
pub struct WebhookArgs {
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: WebhookCommand,
}

#[derive(Subcommand)]
enum WebhookCommand {
    /// List the workspace's webhooks.
    List,
    /// Show one webhook.
    Get { id: String },
    /// Create a webhook and print its signing secret, once.
    Create {
        /// Public https:// address that receives the events (--url is the GitFacet server).
        #[arg(long)]
        target_url: String,
        /// Service account whose read access limits what is sent, such as agent-ci.
        #[arg(long)]
        as_identity: String,
        /// Event to send. Repeat it, or separate several with commas.
        #[arg(long = "event", required = true, value_delimiter = ',', value_parser = EVENTS)]
        events: Vec<String>,
        /// Only this repository, instead of every one in the workspace.
        #[arg(long)]
        repo_id: Option<String>,
        /// Create it without sending anything yet.
        #[arg(long)]
        disabled: bool,
    },
    /// Change a webhook. What you do not mention stays the same.
    #[command(group(ArgGroup::new("change").required(true).multiple(true)))]
    Update {
        id: String,
        /// Public https:// address that receives the events (--url is the GitFacet server).
        #[arg(long, group = "change")]
        target_url: Option<String>,
        /// Service account whose read access limits what is sent.
        #[arg(long, group = "change")]
        as_identity: Option<String>,
        /// Event to send, replacing the current list. Repeat it, or separate several with commas.
        #[arg(long = "event", group = "change", value_delimiter = ',', value_parser = EVENTS)]
        events: Vec<String>,
        /// Only this repository.
        #[arg(long, group = "change", conflicts_with = "clear_repo")]
        repo_id: Option<String>,
        /// Every repository of the workspace.
        #[arg(long, group = "change")]
        clear_repo: bool,
        #[arg(long, group = "change", conflicts_with = "disable")]
        enable: bool,
        #[arg(long, group = "change")]
        disable: bool,
    },
    /// Delete a webhook and its history.
    Delete { id: String },
    /// List the latest delivery attempts, newest first.
    Deliveries { id: String },
    /// Send a test event now.
    Test { id: String },
    /// Send a past delivery again.
    Redeliver {
        id: String,
        /// First column of `gfct webhook deliveries`.
        delivery_id: String,
    },
}

const EVENTS: [&str; 5] = ["push", "branch", "pull_request", "ci_run", "permissions"];

#[derive(Args)]
pub struct AuditLogArgs {
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: AuditLogCommand,
}

#[derive(Subcommand)]
enum AuditLogCommand {
    /// List security events, newest first.
    List {
        /// Such as webhook.created or member.removed.
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        actor_id: Option<String>,
        /// Such as webhook or member.
        #[arg(long)]
        resource_type: Option<String>,
        /// Date (2026-01-31) or time (2026-01-31T08:00:00Z).
        #[arg(long)]
        from: Option<String>,
        /// Same. A date includes that whole day (UTC).
        #[arg(long)]
        to: Option<String>,
        /// Continue from the cursor given with the previous page.
        #[arg(long)]
        cursor: Option<String>,
        /// Events per page (50 unless specified, at most 5000).
        #[arg(long)]
        limit: Option<u32>,
        /// Print CSV. The cursor of the next page goes to standard error.
        #[arg(long)]
        csv: bool,
    },
}

#[derive(Args)]
pub struct ServiceAccountArgs {
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: ServiceAccountCommand,
}

#[derive(Subcommand)]
enum ServiceAccountCommand {
    /// Manage client secrets (the account's owner and repository admins).
    Secret {
        #[command(subcommand)]
        command: SecretCommand,
    },
}

#[derive(Args)]
struct Account {
    /// Name of the service account, such as agent-ci.
    account: String,
    /// Repository whose directory declares the account.
    #[arg(long)]
    repo_id: String,
}

impl Account {
    fn secrets(&self) -> String {
        format!(
            "/repos/{}/service-accounts/{}/secrets",
            urlencoding::encode(&self.repo_id),
            urlencoding::encode(&self.account)
        )
    }
}

#[derive(Subcommand)]
enum SecretCommand {
    /// List the secrets of an account, without their values.
    List {
        #[command(flatten)]
        account: Account,
    },
    /// Create a secret and print it, once.
    Create {
        #[command(flatten)]
        account: Account,
        /// What the secret is for, such as github-actions.
        #[arg(long)]
        name: String,
    },
    /// Revoke a secret.
    Revoke {
        #[command(flatten)]
        account: Account,
        /// First column of `gfct service-account secret list`.
        secret_id: String,
    },
}

fn events(webhook: &Value) -> String {
    let events = webhook["events"].as_array().into_iter().flatten();
    let names: Vec<_> = events
        .filter_map(|e| e.as_str().map(crate::login::sanitize))
        .collect();
    names.join(",")
}

fn state(webhook: &Value) -> &'static str {
    if webhook["enabled"] == true {
        "enabled"
    } else {
        "disabled"
    }
}

fn print_webhook(webhook: &Value) {
    println!("Webhook:  {}", text(webhook, "id"));
    println!("Address:  {}", text(webhook, "url"));
    println!("Events:   {}", events(webhook));
    println!("Reads as: {}", text(webhook, "as_identity"));
    println!(
        "Scope:    {}",
        webhook["repo_id"].as_str().map_or_else(
            || "every repository".into(),
            |id| format!("repository {}", crate::login::sanitize(id))
        )
    );
    println!("State:    {}", state(webhook));
}

fn delivery_line(d: &Value) -> String {
    let outcome = match (d["http_status"].as_u64(), d["error"].as_str()) {
        (Some(status), _) => format!("HTTP {status}"),
        (None, Some(error)) => crate::login::sanitize(error).replace('_', " "),
        (None, None) => "-".into(),
    };
    format!(
        "{}  {}  {}  {}  {}",
        text(d, "id"),
        text(d, "attempted_at"),
        text(d, "event"),
        text(d, "status"),
        outcome
    )
}

pub fn webhook(args: WebhookArgs) -> Result<ExitCode> {
    let target = &args.target;
    let json = target.api.json;
    let one = |id: &str| format!("/webhooks/{}", urlencoding::encode(id));
    let send = |id: &str, body: Value| {
        let path = format!("{}/deliveries", one(id));
        finish(
            json,
            target.call(Method::POST, &path, Some(body)),
            |value| println!("{}", delivery_line(&value["delivery"])),
        )
    };
    match args.command {
        WebhookCommand::List => {
            finish(json, target.call(Method::GET, "/webhooks", None), |value| {
                each(value, "webhooks", "No webhook.", |w| {
                    format!(
                        "{}  {}  {}  {}  as {}",
                        text(w, "id"),
                        state(w),
                        text(w, "url"),
                        events(w),
                        text(w, "as_identity")
                    )
                })
            })
        }
        WebhookCommand::Get { id } => {
            finish(json, target.call(Method::GET, &one(&id), None), |value| {
                print_webhook(&value["webhook"])
            })
        }
        WebhookCommand::Create {
            target_url,
            as_identity,
            events,
            repo_id,
            disabled,
        } => {
            let body = json!({
                "url": target_url, "as_identity": as_identity, "events": events,
                "repo_id": repo_id, "enabled": !disabled,
            });
            finish(
                json,
                target.call(Method::POST, "/webhooks", Some(body)),
                |value| {
                    print_webhook(&value["webhook"]);
                    println!("Secret:   {}", text(value, "secret"));
                    println!(
                        "Store the secret now: it signs every delivery and is not shown again."
                    );
                },
            )
        }
        WebhookCommand::Update {
            id,
            target_url,
            as_identity,
            events,
            repo_id,
            clear_repo,
            enable,
            disable,
        } => {
            let mut body = json!({});
            if let Some(url) = target_url {
                body["url"] = json!(url);
            }
            if let Some(name) = as_identity {
                body["as_identity"] = json!(name);
            }
            if !events.is_empty() {
                body["events"] = json!(events);
            }
            if repo_id.is_some() || clear_repo {
                body["repo_id"] = json!(repo_id);
            }
            if enable || disable {
                body["enabled"] = json!(enable);
            }
            finish(
                json,
                target.call(Method::PATCH, &one(&id), Some(body)),
                |value| print_webhook(&value["webhook"]),
            )
        }
        WebhookCommand::Delete { id } => {
            finish(json, target.call(Method::DELETE, &one(&id), None), |_| {
                println!("Webhook deleted.")
            })
        }
        WebhookCommand::Deliveries { id } => {
            let path = format!("{}/deliveries", one(&id));
            finish(json, target.call(Method::GET, &path, None), |value| {
                each(value, "deliveries", "No delivery yet.", delivery_line)
            })
        }
        WebhookCommand::Test { id } => send(&id, json!({ "action": "test" })),
        WebhookCommand::Redeliver { id, delivery_id } => {
            send(&id, json!({ "action": "redeliver", "id": delivery_id }))
        }
    }
}

pub fn audit_log(args: AuditLogArgs) -> Result<ExitCode> {
    let target = &args.target;
    let AuditLogCommand::List {
        action,
        actor_id,
        resource_type,
        from,
        to,
        cursor,
        limit,
        csv,
    } = args.command;
    if csv && target.api.json {
        bail!("choose one of --csv and --json");
    }
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in [
        ("action", action),
        ("actor_id", actor_id),
        ("resource_type", resource_type),
        ("from", from),
        ("to", to),
        ("cursor", cursor),
        ("limit", limit.map(|n| n.to_string())),
        ("format", csv.then(|| "csv".into())),
    ] {
        if let Some(value) = value {
            query.append_pair(name, &value);
        }
    }
    let query = query.finish();
    let path = if query.is_empty() {
        "/audit-log".into()
    } else {
        format!("/audit-log?{query}")
    };
    if csv {
        let path = target.path(&path)?;
        let (file, next) = Session::open(&target.api)?.csv(&path)?;
        print!("{file}");
        if let Some(next) = next {
            eprintln!("Next page: --cursor {}", crate::login::sanitize(&next));
        }
        return Ok(ExitCode::SUCCESS);
    }
    finish(
        target.api.json,
        target.call(Method::GET, &path, None),
        |value| {
            each(value, "events", "No event.", |e| {
                format!(
                    "{}  {}  {}  {} {}",
                    text(e, "created_at"),
                    text(e, "actor_id"),
                    text(e, "action"),
                    text(e, "resource_type"),
                    text(e, "resource_id")
                )
            });
            if value["next_cursor"].is_string() {
                println!("Next page: --cursor {}", text(value, "next_cursor"));
            }
        },
    )
}

pub fn service_account(args: ServiceAccountArgs) -> Result<ExitCode> {
    let target = &args.target;
    let json = target.api.json;
    let ServiceAccountCommand::Secret { command } = args.command;
    match command {
        SecretCommand::List { account } => finish(
            json,
            target.call(Method::GET, &account.secrets(), None),
            |value| {
                println!("Client ID: {}", text(value, "clientId"));
                each(value, "secrets", "No secret.", |s| {
                    format!(
                        "{}  {}  created {} by {}  last used {}",
                        text(s, "id"),
                        text(s, "name"),
                        day(s, "createdAt"),
                        text(s, "createdBy"),
                        s["lastUsedAt"]
                            .as_str()
                            .map_or_else(|| "never".into(), |_| day(s, "lastUsedAt"))
                    )
                })
            },
        ),
        SecretCommand::Create { account, name } => finish(
            json,
            target.call(
                Method::POST,
                &account.secrets(),
                Some(json!({ "name": name })),
            ),
            |value| {
                println!("Client ID: {}", text(value, "clientId"));
                println!("Secret:    {}", text(value, "secret"));
                println!("Store the secret now: it is not shown again.");
            },
        ),
        SecretCommand::Revoke { account, secret_id } => finish(
            json,
            target.call(
                Method::DELETE,
                &account.secrets(),
                Some(json!({ "secretId": secret_id })),
            ),
            |_| println!("Secret revoked."),
        ),
    }
}
