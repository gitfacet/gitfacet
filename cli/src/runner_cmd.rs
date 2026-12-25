//! `gfct runner`: the self-hosted runner pools of a workspace, over the control-plane API (see
//! `api`). The machines themselves run `gfct-runner`, another program.
//!
//! A registration token is a one-time credential: it is printed alone on standard output, so that
//! `$(...)` captures it, and is never stored.

use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{json, Value};

use crate::api::{env_value, finish, text, ApiArgs};
use crate::control::{call, day, each};
use crate::login::sanitize;

const WORKSPACE_VAR: &str = "GF_WORKSPACE";

#[derive(Args)]
pub struct RunnerArgs {
    #[command(flatten)]
    api: ApiArgs,
    /// Handle of the workspace (else GF_WORKSPACE).
    #[arg(long, short = 'w', global = true)]
    workspace: Option<String>,
    #[command(subcommand)]
    command: RunnerCommand,
}

#[derive(Subcommand)]
enum RunnerCommand {
    /// Manage runner pools: a job runs in the oldest pool that has all its `runs_on` labels.
    Pool {
        #[command(subcommand)]
        command: PoolCommand,
    },
    /// Manage the tokens that let a machine join a pool.
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// List the runners of a pool.
    List { pool_id: String },
    /// Revoke a runner: it stops receiving jobs.
    Revoke { pool_id: String, runner_id: String },
}

#[derive(Subcommand)]
enum PoolCommand {
    /// List the pools of the workspace.
    List,
    /// Show a pool and its runners.
    Get { pool_id: String },
    /// Create a pool and print its first registration token, shown once.
    Create {
        /// Lowercase letters, digits, dots, dashes and underscores.
        #[arg(long)]
        name: String,
        /// Label that jobs ask for in `runs_on`. Repeat for several [default: the pool's name].
        #[arg(long = "label", value_name = "LABEL")]
        labels: Vec<String>,
        /// Public key made by `gfct-runner keygen-encryption` [default: the key of the first
        /// runner that is not single-use].
        #[arg(long, value_name = "BASE64")]
        encryption_public_key: Option<String>,
        /// The first token only registers a single-use runner (`gfct-runner register --ephemeral`).
        #[arg(long)]
        ephemeral_only: bool,
    },
    /// Replace the labels or the encryption key of a pool.
    Update {
        pool_id: String,
        /// New label. Repeat for several: together they replace the current ones.
        #[arg(
            long = "label",
            value_name = "LABEL",
            required_unless_present = "encryption_public_key"
        )]
        labels: Vec<String>,
        /// New public key. Deletes the secrets stored for another key: deposit them again.
        #[arg(long, value_name = "BASE64")]
        encryption_public_key: Option<String>,
    },
    /// Disable a pool: revokes its runners, cancels its waiting jobs and deletes its secrets.
    Delete { pool_id: String },
}

#[derive(Subcommand)]
enum TokenCommand {
    /// Print a token that registers one runner, shown once.
    Create {
        pool_id: String,
        /// Only for a single-use runner (`gfct-runner register --ephemeral`).
        #[arg(long)]
        ephemeral_only: bool,
    },
}

/// Labels of a pool or a runner.
fn labels(item: &Value) -> Vec<String> {
    let labels = item["labels"].as_array().into_iter().flatten();
    labels.filter_map(|l| l.as_str().map(sanitize)).collect()
}

fn runners(pool: &Value) -> &[Value] {
    pool["runners"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn pool_line(pool: &Value) -> String {
    format!(
        "{}  {}  labels: {}  runners: {}",
        text(pool, "id"),
        text(pool, "name"),
        labels(pool).join(", "),
        runners(pool).len()
    )
}

fn runner_line(runner: &Value) -> String {
    let mut line = format!("{}  {}", text(runner, "id"), text(runner, "name"));
    if runner["ephemeral"] == true {
        line += "  single-use";
    }
    if runner["opens_secrets"] != true {
        line += "  no secrets";
    }
    // Labels only restrict what a runner takes: without any, it takes every job of its pool.
    let only = labels(runner);
    if !only.is_empty() {
        line += &format!("  only: {}", only.join(", "));
    }
    let seen = match runner["last_seen_at"].as_str() {
        Some(_) => format!("last seen {}", day(runner, "last_seen_at")),
        None => "never seen".into(),
    };
    format!("{line}  {seen}")
}

fn print_runners(pool: &Value) {
    each(pool, "runners", "No runner registered.", runner_line);
}

fn print_pool(pool: &Value) {
    println!("{}", pool_line(pool));
    match pool["encryption_key_id"].as_str() {
        Some(id) => println!("Encryption key: {}", sanitize(id)),
        None => println!("No encryption key yet: jobs that use secrets are skipped."),
    }
    print_runners(pool);
}

/// The token alone on standard output, everything about it on standard error.
fn print_token(value: &Value) {
    let ephemeral = value["ephemeral_only"] == true;
    eprintln!(
        "Registration token for one {}runner, valid until {}. It is shown only once and not saved: use it now with `gfct-runner register{}`.",
        if ephemeral { "single-use " } else { "" },
        text(value, "expires_at"),
        if ephemeral { " --ephemeral" } else { "" },
    );
    println!("{}", text(value, "registration_token"));
}

/// Fails rather than let a script use an answer without a token.
fn with_token(value: Value) -> Result<Value> {
    value["registration_token"]
        .as_str()
        .context("the server returned no registration token")?;
    Ok(value)
}

pub fn run(args: RunnerArgs) -> Result<ExitCode> {
    let api = &args.api;
    let workspace = args.workspace.or_else(|| env_value(WORKSPACE_VAR));
    // `path` starts after `/runner-pools`.
    let call = |method: Method, path: &str, body: Option<Value>| {
        let slug = workspace.as_deref().with_context(|| {
            format!("which workspace? Add --workspace <handle> or set {WORKSPACE_VAR}")
        })?;
        let slug = urlencoding::encode(slug);
        let path = format!("/workspaces/{slug}/runner-pools{path}");
        call(api, method, &path, body)
    };
    let pool_path = |id: &str| format!("/{}", urlencoding::encode(id));
    match args.command {
        RunnerCommand::Pool { command } => match command {
            PoolCommand::List => finish(api.json, call(Method::GET, "", None), |value| {
                each(value, "pools", "No runner pool yet.", pool_line)
            }),
            PoolCommand::Get { pool_id } => finish(
                api.json,
                call(Method::GET, &pool_path(&pool_id), None),
                |value| print_pool(&value["pool"]),
            ),
            PoolCommand::Create {
                name,
                mut labels,
                encryption_public_key,
                ephemeral_only,
            } => {
                if labels.is_empty() {
                    labels.push(name.clone());
                }
                let mut body =
                    json!({ "name": name, "labels": labels, "ephemeral_only": ephemeral_only });
                if let Some(key) = encryption_public_key {
                    body["encryption_public_key_b64"] = json!(key);
                }
                finish(
                    api.json,
                    call(Method::POST, "", Some(body)).and_then(with_token),
                    |value| {
                        eprintln!("Created {}", pool_line(&value["pool"]));
                        print_token(value);
                    },
                )
            }
            PoolCommand::Update {
                pool_id,
                labels,
                encryption_public_key,
            } => {
                let mut body = json!({});
                if !labels.is_empty() {
                    body["labels"] = json!(labels);
                }
                if let Some(key) = encryption_public_key {
                    body["encryption_public_key_b64"] = json!(key);
                }
                finish(
                    api.json,
                    call(Method::PATCH, &pool_path(&pool_id), Some(body)),
                    |value| println!("Updated {}", pool_line(&value["pool"])),
                )
            }
            PoolCommand::Delete { pool_id } => finish(
                api.json,
                call(Method::DELETE, &pool_path(&pool_id), None),
                |_| println!("Pool disabled."),
            ),
        },
        RunnerCommand::Token {
            command:
                TokenCommand::Create {
                    pool_id,
                    ephemeral_only,
                },
        } => {
            let path = format!("{}/tokens", pool_path(&pool_id));
            let body = json!({ "ephemeral_only": ephemeral_only });
            finish(
                api.json,
                call(Method::POST, &path, Some(body)).and_then(with_token),
                print_token,
            )
        }
        RunnerCommand::List { pool_id } => finish(
            api.json,
            call(Method::GET, &pool_path(&pool_id), None)
                .map(|value| json!({ "runners": runners(&value["pool"]) })),
            print_runners,
        ),
        RunnerCommand::Revoke { pool_id, runner_id } => {
            let runner = urlencoding::encode(&runner_id);
            let path = format!("{}/runners/{runner}", pool_path(&pool_id));
            finish(api.json, call(Method::DELETE, &path, None), |_| {
                println!("Runner revoked.")
            })
        }
    }
}
