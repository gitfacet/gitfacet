//! `gfct member` and `gfct repo`: the people and the repositories of one workspace, over the
//! control-plane API (see `api`). The server decides what the caller may do.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::api::{finish, text, texts};
use crate::control::{each, role};
use crate::ops::Target;

/// `/members/<id>`, each segment encoded.
fn path(segments: &[&str]) -> String {
    let encoded = segments.iter().map(|s| urlencoding::encode(s));
    encoded.map(|s| format!("/{s}")).collect()
}

#[derive(Clone, Copy, ValueEnum)]
enum Role {
    Member,
    Admin,
}

impl Role {
    fn id(self) -> &'static str {
        match self {
            Self::Member => "org:member",
            Self::Admin => "org:admin",
        }
    }
}

#[derive(Args)]
pub struct MemberArgs {
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: MemberCommand,
}

#[derive(Subcommand)]
enum MemberCommand {
    /// List the members and the pending invitations.
    List,
    /// Invite people by email (workspace admins).
    Invite {
        #[arg(required = true, value_name = "EMAIL")]
        emails: Vec<String>,
        #[arg(long, value_enum, default_value = "member")]
        role: Role,
        /// Do not email them.
        #[arg(long)]
        no_notify: bool,
    },
    /// Cancel a pending invitation (workspace admins).
    RevokeInvite {
        /// From `gfct member list`.
        invitation_id: String,
    },
    /// Make someone an admin or a plain member (workspace admins).
    SetRole {
        /// From `gfct member list`.
        user_id: String,
        #[arg(long, value_enum)]
        role: Role,
    },
    /// Take someone out of the workspace (workspace admins).
    Remove {
        /// From `gfct member list`.
        user_id: String,
    },
}

#[derive(Args)]
pub struct RepoArgs {
    #[command(flatten)]
    target: Target,
    #[command(subcommand)]
    command: RepoCommand,
}

#[derive(Subcommand)]
enum RepoCommand {
    /// List the repositories.
    List,
    /// Create a repository hosted by GitFacet (workspace admins).
    Create {
        /// Name used in addresses: lowercase letters, digits, dots, hyphens and underscores.
        repo_slug: String,
        /// Name of the main branch, where the storage lets GitFacet choose it.
        #[arg(long, value_name = "BRANCH")]
        default_branch: Option<String>,
    },
    /// Open or close a repository (workspace admins).
    Update {
        /// From `gfct repo list`.
        repo_id: String,
        /// Open it to Git and to the reader.
        #[arg(long, required_unless_present = "disable", conflicts_with = "disable")]
        enable: bool,
        /// Close it to everyone. Nothing is deleted.
        #[arg(long)]
        disable: bool,
    },
    /// Decide what a pull request needs before it merges (workspace admins).
    Protection {
        #[command(subcommand)]
        command: ProtectionCommand,
    },
}

#[derive(Subcommand)]
enum ProtectionCommand {
    /// Show the merge protection of a repository.
    Get {
        /// From `gfct repo list`.
        repo_id: String,
    },
    /// Change the settings you give, and keep the others.
    Set {
        /// From `gfct repo list`.
        repo_id: String,
        #[command(flatten)]
        policy: PolicyArgs,
    },
    /// Forget every setting: pull requests merge without these rules.
    Reset {
        /// From `gfct repo list`.
        repo_id: String,
    },
}

// A switch reads `--enabled` or `--enabled=false`.
#[derive(Args)]
#[group(required = true, multiple = true)]
struct PolicyArgs {
    /// Turn the protection on, or off with `--enabled=false`.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    enabled: Option<bool>,
    /// The default branch only changes through pull requests. Saved, but not enforced yet: direct
    /// pushes still go through.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    require_pr: Option<bool>,
    /// Approvals every pull request needs.
    #[arg(long, value_name = "NUMBER")]
    required_approvals: Option<u8>,
    /// Every inline discussion must be resolved.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    require_resolved_threads: Option<bool>,
    /// Checks that must pass on every pull request, separated by commas. Empty for none.
    #[arg(long, value_name = "NAMES", value_delimiter = ',')]
    required_checks: Option<Vec<String>>,
    /// Paths with stricter rules, separated by commas, such as `deploy/**`. Empty for none.
    #[arg(long, value_name = "PATTERNS", value_delimiter = ',')]
    protected_paths: Option<Vec<String>>,
    /// A change to a protected path needs the approval of someone else.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    require_third_party_approval: Option<bool>,
    /// A change to a protected path needs every check to pass.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    require_green_ci: Option<bool>,
    /// Read settings from a JSON file (`-`: standard input), such as the answer of `get --json`.
    /// The other options win over it.
    #[arg(long, value_name = "FILE")]
    from_json: Option<PathBuf>,
}

impl PolicyArgs {
    /// The settings to change, under the API's names.
    fn changes(self) -> Result<Value> {
        let list = |items: Vec<String>| -> Vec<String> {
            let items = items.into_iter().map(|item| item.trim().to_string());
            items.filter(|item| !item.is_empty()).collect()
        };
        let mut changes = match &self.from_json {
            Some(file) => read_policy(file)?,
            None => Map::new(),
        };
        let given = [
            ("enabled", self.enabled.map(Value::from)),
            (
                "requirePullRequestOnDefaultBranch",
                self.require_pr.map(Value::from),
            ),
            (
                "requiredApprovals",
                self.required_approvals.map(Value::from),
            ),
            (
                "requireResolvedThreads",
                self.require_resolved_threads.map(Value::from),
            ),
            (
                "requiredChecks",
                self.required_checks.map(|v| list(v).into()),
            ),
            (
                "protectedPaths",
                self.protected_paths.map(|v| list(v).into()),
            ),
            (
                "requireThirdPartyApproval",
                self.require_third_party_approval.map(Value::from),
            ),
            ("requireGreenCi", self.require_green_ci.map(Value::from)),
        ];
        for (key, value) in given {
            if let Some(value) = value {
                changes.insert(key.into(), value);
            }
        }
        Ok(Value::Object(changes))
    }
}

/// Settings from a file, either bare or under `policy` as the API returns them.
fn read_policy(file: &Path) -> Result<Map<String, Value>> {
    let mut content = String::new();
    let read = if file == Path::new("-") {
        std::io::stdin().read_to_string(&mut content)
    } else {
        std::fs::File::open(file).and_then(|mut f| f.read_to_string(&mut content))
    };
    read.with_context(|| format!("cannot read {}", file.display()))?;
    let mut value: Value = serde_json::from_str(&content)
        .with_context(|| format!("{} is not JSON", file.display()))?;
    if let Some(policy) = value.get_mut("policy") {
        value = policy.take();
    }
    match value {
        Value::Object(policy) if !policy.is_empty() => Ok(policy),
        _ => bail!("{} holds no merge protection settings", file.display()),
    }
}

fn print_policy(value: &Value) {
    let policy = &value["policy"];
    if policy.is_null() {
        println!("No merge protection: pull requests merge without these rules.");
        return;
    }
    let list = |key: &str| match texts(policy, key) {
        items if items.is_empty() => "none".into(),
        items => items.join(", "),
    };
    let needed = |key: &str| match policy[key] == true {
        true => "required",
        false => "not required",
    };
    match policy["enabled"] == true {
        true => println!("Merge protection is on."),
        false => println!("Merge protection is off: these rules wait for `--enabled`."),
    }
    println!("Every pull request");
    println!("  approvals: {}", policy["requiredApprovals"]);
    println!("  passing checks: {}", list("requiredChecks"));
    println!(
        "  resolved discussions: {}",
        needed("requireResolvedThreads")
    );
    match policy["requirePullRequestOnDefaultBranch"] == true {
        true => println!("  no direct push to the default branch: saved, not enforced yet"),
        false => println!("  no direct push to the default branch: not required"),
    }
    println!("Protected paths: {}", list("protectedPaths"));
    println!(
        "  approval of someone else: {}",
        needed("requireThirdPartyApproval")
    );
    println!("  every check passing: {}", needed("requireGreenCi"));
}

fn print_team(value: &Value) {
    each(value, "members", "No member.", |m| {
        format!(
            "{}  {}  {}  {}",
            text(m, "userId"),
            text(m, "email"),
            text(m, "name"),
            role(m)
        )
    });
    println!();
    each(value, "invitations", "No pending invitation.", |i| {
        format!(
            "{}  {}  invited as {}",
            text(i, "id"),
            text(i, "email"),
            role(i)
        )
    });
}

fn print_invited(value: &Value, no_notify: bool) {
    let sent = texts(value, "sent");
    for email in &sent {
        println!("Invited {email}");
    }
    for skipped in value["skipped"].as_array().into_iter().flatten() {
        let reason = match skipped["reason"].as_str() {
            Some("member") => "already a member",
            _ => "already invited",
        };
        println!("Skipped {}: {reason}", text(skipped, "email"));
    }
    if no_notify && !sent.is_empty() {
        println!("No email was sent: they join with `gfct invitation list`, or by signing in to the web app.");
    }
}

pub fn member(args: MemberArgs) -> Result<ExitCode> {
    let target = &args.target;
    match args.command {
        MemberCommand::List => finish(
            target.api.json,
            target.call(Method::GET, &path(&["members"]), None),
            print_team,
        ),
        MemberCommand::Invite {
            emails,
            role,
            no_notify,
        } => {
            let body = json!({ "emails": emails, "role": role.id(), "notify": !no_notify });
            finish(
                target.api.json,
                target.call(Method::POST, &path(&["invitations"]), Some(body)),
                |value| print_invited(value, no_notify),
            )
        }
        MemberCommand::RevokeInvite { invitation_id } => finish(
            target.api.json,
            target.call(
                Method::DELETE,
                &path(&["invitations", &invitation_id]),
                None,
            ),
            |_| println!("Invitation revoked."),
        ),
        MemberCommand::SetRole { user_id, role } => {
            let body = json!({ "role": role.id() });
            finish(
                target.api.json,
                target.call(Method::PATCH, &path(&["members", &user_id]), Some(body)),
                |value| println!("Role set to {}.", self::role(value)),
            )
        }
        MemberCommand::Remove { user_id } => finish(
            target.api.json,
            target.call(Method::DELETE, &path(&["members", &user_id]), None),
            |_| println!("Removed from the workspace."),
        ),
    }
}

fn state(repo: &Value) -> String {
    match repo["provisioningState"].as_str() {
        Some(state) if state != "ready" => format!("creation {}", crate::login::sanitize(state)),
        _ if repo["enabled"] == true => "open".into(),
        _ => "closed".into(),
    }
}

/// Repositories hosted by GitFacet, then those of the connected GitHub accounts.
fn print_repos(value: &Value) {
    let hosted = value["managedRepos"].as_array().into_iter().flatten();
    let accounts = value["installations"].as_array().into_iter().flatten();
    let connected = accounts.flat_map(|a| a["repos"].as_array().into_iter().flatten());
    let lines: Vec<String> = hosted
        .map(|r| (r, text(r, "repoSlug"), "GitFacet"))
        .chain(connected.map(|r| (r, text(r, "githubRepo"), "GitHub")))
        .map(|(r, name, host)| {
            let (id, branch) = (text(r, "id"), text(r, "defaultBranch"));
            format!("{id}  {name}  {branch}  {}  on {host}", state(r))
        })
        .collect();
    if lines.is_empty() {
        println!("No repository yet.");
    }
    for line in lines {
        println!("{line}");
    }
}

pub fn repo(args: RepoArgs) -> Result<ExitCode> {
    let target = &args.target;
    match args.command {
        RepoCommand::List => finish(
            target.api.json,
            target.call(Method::GET, &path(&["repos"]), None),
            print_repos,
        ),
        RepoCommand::Create {
            repo_slug,
            default_branch,
        } => {
            let mut body = json!({ "repoSlug": repo_slug });
            if let Some(branch) = &default_branch {
                body["defaultBranch"] = json!(branch);
            }
            finish(
                target.api.json,
                target.call(Method::POST, &path(&["repos"]), Some(body)),
                |value| {
                    let repo = &value["repo"];
                    let verb = match value["created"] == true {
                        true => "Created",
                        false => "Already there:",
                    };
                    println!("{verb} {}  {}", text(repo, "publicName"), text(repo, "id"));
                    let branch = text(repo, "defaultBranch");
                    if default_branch.is_some_and(|asked| asked != branch) {
                        println!("Its default branch is {branch}, not the one you asked for.");
                    }
                },
            )
        }
        RepoCommand::Update {
            repo_id, enable, ..
        } => finish(
            target.api.json,
            target.call(
                Method::PATCH,
                &path(&["repos", &repo_id]),
                Some(json!({ "enabled": enable })),
            ),
            |value| println!("Repository {}.", state(value)),
        ),
        RepoCommand::Protection { command } => {
            let (method, repo_id, body) = match command {
                ProtectionCommand::Get { repo_id } => (Method::GET, repo_id, Ok(None)),
                ProtectionCommand::Set { repo_id, policy } => {
                    (Method::PUT, repo_id, policy.changes().map(Some))
                }
                ProtectionCommand::Reset { repo_id } => (Method::DELETE, repo_id, Ok(None)),
            };
            let rest = path(&["repos", &repo_id, "pull-protection"]);
            finish(
                target.api.json,
                body.and_then(|body| target.call(method, &rest, body)),
                print_policy,
            )
        }
    }
}
