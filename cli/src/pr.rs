//! Native pull requests, always through the authenticated Git origin.
use anyhow::{bail, Context, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use std::{path::Path, process::ExitCode, time::Duration};

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Open a request from an already published branch.
    Create {
        #[arg(long)]
        source: String,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: Option<String>,
        /// Open as a draft, which cannot be merged until `gfct pr ready`.
        #[arg(long)]
        draft: bool,
    },
    /// Search visible titles, descriptions and discussion.
    List {
        #[arg(long)]
        search: Option<String>,
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        before: Option<u32>,
    },
    View {
        number: u32,
    },
    Diff {
        number: u32,
    },
    Checks {
        number: u32,
    },
    /// Use the revision shown by view or diff.
    Comment {
        number: u32,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        body: String,
        #[arg(long,requires_all=["side","line"])]
        path: Option<String>,
        #[arg(long,requires="path",value_parser=["old","new"])]
        side: Option<String>,
        #[arg(long, requires = "path")]
        line: Option<u32>,
    },
    Review {
        number: u32,
        #[arg(long)]
        revision: String,
        #[arg(long,value_parser=["approve","comment","request_changes"])]
        opinion: String,
        #[arg(long)]
        body: Option<String>,
    },
    Close {
        number: u32,
        #[arg(long)]
        revision: String,
    },
    /// Mark a draft as ready to merge.
    Ready {
        number: u32,
        /// Convert back to a draft instead.
        #[arg(long)]
        undo: bool,
    },
    /// Change the title or the description.
    #[command(group(clap::ArgGroup::new("change").required(true).multiple(true)))]
    Edit {
        number: u32,
        #[arg(long, group = "change")]
        title: Option<String>,
        #[arg(long, group = "change")]
        description: Option<String>,
    },
    /// Request a review, or withdraw the request.
    Reviewer {
        #[command(subcommand)]
        command: Reviewer,
    },
    /// Publish this exact reviewed revision, without retrying on transport failure.
    Merge {
        number: u32,
        #[arg(long)]
        revision: String,
        #[arg(long,value_parser=["squash","rebase","merge"])]
        strategy: String,
        /// Try to delete the source branch after a confirmed merge.
        #[arg(long)]
        delete_branch: bool,
    },
}
#[derive(Subcommand)]
enum Reviewer {
    /// The person must be able to read the whole pull request.
    Add {
        number: u32,
        /// User ID or verified email of a workspace member.
        reviewer: String,
    },
    #[command(visible_alias = "remove")]
    Rm { number: u32, reviewer: String },
}

fn operation() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let id = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    ))
}
fn payload(c: Command) -> Result<Value> {
    use Command::*;
    let (n, mut command) = match c {
        Create {
            source,
            target,
            title,
            description,
            draft,
        } => (
            None,
            json!({"action":"create","source":source,"target":target,"title":title,"description":description,"draft":draft.then_some(true)}),
        ),
        List {
            search,
            state,
            before,
        } => (
            None,
            json!({"action":"list","q":search,"state":state,"before":before}),
        ),
        View { number } => (Some(number), json!({"action":"view"})),
        Diff { number } => (Some(number), json!({"action":"diff"})),
        Checks { number } => (Some(number), json!({"action":"checks"})),
        Comment {
            number,
            revision,
            body,
            path,
            side,
            line,
        } => (
            Some(number),
            json!({"action":"comment","revision":revision,"body":body,"path":path,"side":side,"line":line}),
        ),
        Review {
            number,
            revision,
            opinion,
            body,
        } => (
            Some(number),
            json!({"action":"review","revision":revision,"opinion":opinion,"body":body}),
        ),
        Close { number, revision } => (Some(number), json!({"action":"close","revision":revision})),
        Ready { number, undo } => (
            Some(number),
            json!({"action": if undo { "convert_to_draft" } else { "ready" }}),
        ),
        Edit {
            number,
            title,
            description,
        } => (
            Some(number),
            json!({"action":"edit","title":title,"description":description}),
        ),
        Reviewer { command } => {
            let (action, number, reviewer) = match command {
                self::Reviewer::Add { number, reviewer } => ("request_reviewer", number, reviewer),
                self::Reviewer::Rm { number, reviewer } => ("remove_reviewer", number, reviewer),
            };
            (Some(number), json!({"action":action,"reviewer":reviewer}))
        }
        Merge {
            number,
            revision,
            strategy,
            delete_branch,
        } => (
            Some(number),
            json!({"action":"merge","revision":revision,"strategy":strategy,"operation":operation()?,"delete_source_branch":delete_branch.then_some(true)}),
        ),
    };
    command.as_object_mut().unwrap().retain(|_, v| !v.is_null());
    let mut request = json!({"command":command});
    if let Some(n) = n {
        request["number"] = json!(n);
    }
    Ok(request)
}

fn send(url: &str, token: &str, data: &Value) -> Result<(bool, Value)> {
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(160))
        .build()?;
    let response = client
        .post(url)
        .basic_auth("gfct", Some(token))
        .json(data)
        .send()?;
    let status = response.status();
    if status.is_redirection() {
        bail!("redirect refused")
    }
    let value = response
        .json::<Value>()
        .context("invalid review response")?;
    if data["command"]["action"] == "merge"
        && (status.is_server_error() || (status.is_success() && value["state"] != "merged"))
    {
        bail!("merge_outcome_unknown")
    }
    Ok((status.is_success(), value))
}
fn state(item: &Value) -> String {
    let state = crate::login::sanitize(item["state"].as_str().unwrap_or_default());
    if item["draft"] == true {
        state + " (draft)"
    } else {
        state
    }
}
pub fn run(args: Args) -> Result<ExitCode> {
    let request = payload(args.command)?;
    let result = crate::sync::pull_endpoint(Path::new("."));
    let (ok, value) = match result {
        Ok((url, token)) => send(&url, &token, &request).unwrap_or_else(|_| {
            let error = if request["command"]["action"] == "merge" {
                "merge_outcome_unknown"
            } else {
                "unavailable"
            };
            (false, json!({"error":error}))
        }),
        Err(_) => (false, json!({"error":"profile_or_repository_unavailable"})),
    };
    if args.json {
        println!("{value}");
    } else if !ok {
        if value["error"] == "merge_outcome_unknown" {
            eprintln!("Merge outcome unknown. Check gfct pr view before trying again.");
        } else {
            eprintln!(
                "gfct pr: {}",
                crate::login::sanitize(value["error"].as_str().unwrap_or("unavailable"))
            );
        }
    } else if let Some(items) = value["items"].as_array() {
        for item in items {
            println!(
                "#{}  {}  {}",
                item["number"],
                state(item),
                crate::login::sanitize(item["title"].as_str().unwrap_or_default())
            );
        }
        if items.is_empty() {
            println!("No matching pull requests.");
        }
        if let Some(n) = value["before"].as_u64() {
            println!("More results: --before {n}");
        }
    } else if let Some(files) = value["files"].as_array() {
        println!(
            "Revision {}",
            value["revision"].as_str().unwrap_or_default()
        );
        for file in files {
            println!(
                "{}",
                file["diff"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .collect::<String>()
            );
        }
    } else if let Some(number) = value["number"].as_u64() {
        let field = |key: &str| crate::login::sanitize(value[key].as_str().unwrap_or_default());
        if value["title"].is_string() {
            println!("#{number}  {}  {}", state(&value), field("title"));
            println!(
                "{} -> {}  by {}",
                field("source"),
                field("target"),
                field("opener")
            );
            println!("{}", field("description"));
        } else if value["draft"].is_boolean() {
            println!(
                "#{number} is {}",
                if value["draft"] == true {
                    "a draft"
                } else {
                    "ready to merge"
                }
            );
        } else {
            println!("Opened #{number}");
        }
        if value["revision"].is_string() {
            println!("Revision {}", field("revision"));
        }
        for item in value["reviewers"].as_array().into_iter().flatten() {
            let reviewer = item["reviewer"].as_str().unwrap_or_default();
            println!("Review requested from {}", crate::login::sanitize(reviewer));
        }
        for item in value["feedback"].as_array().into_iter().flatten() {
            let text = |key: &str| crate::login::sanitize(item[key].as_str().unwrap_or_default());
            let outdated = if item["outdated"] == true {
                " (outdated)"
            } else {
                ""
            };
            let anchor = if item["path"].is_string() {
                format!(" {} {} line {}", text("path"), text("side"), item["line"])
            } else {
                String::new()
            };
            let resolved = if item["resolved_at"].is_string() {
                " (resolved)"
            } else {
                ""
            };
            let reply = if item["parent_comment_id"].is_string() {
                "  > "
            } else {
                ""
            };
            println!(
                "{reply}{}  {}{anchor}{outdated}{resolved}  {}",
                text("author"),
                text("opinion"),
                text("body")
            );
        }
        for item in value["checks"].as_array().into_iter().flatten() {
            let state = item["conclusion"]
                .as_str()
                .or_else(|| item["state"].as_str())
                .unwrap_or_default();
            println!(
                "{}  {}",
                crate::login::sanitize(item["name"].as_str().unwrap_or_default()),
                crate::login::sanitize(state)
            );
        }
    } else {
        println!("{}", serde_json::to_string_pretty(&value)?);
        if value["source_branch_deleted"] == false {
            eprintln!("Merged. The source branch was kept: it is still in use, has moved, or you cannot delete it.");
        }
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_and_mutation_wire_contract() {
        assert_eq!(
            payload(Command::List {
                search: None,
                state: None,
                before: None
            })
            .unwrap(),
            json!({"command":{"action":"list"}})
        );
        let p = payload(Command::Merge {
            number: 7,
            revision: "r".into(),
            strategy: "merge".into(),
            delete_branch: false,
        })
        .unwrap();
        assert_eq!(p["number"], 7);
        assert_eq!(p["command"]["operation"].as_str().unwrap().len(), 36);
        // Servers that predate branch deletion refuse the unknown field: send it only on request.
        assert!(p["command"].get("delete_source_branch").is_none());
    }

    #[test]
    fn collaboration_commands_parse_to_their_wire_contract() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        let parse = |line: &str| {
            <Cli as clap::Parser>::try_parse_from(line.split(' '))
                .map(|cli| payload(cli.args.command).unwrap())
        };
        for (line, expected) in [
            (
                "pr create --source topic --title T --draft",
                json!({"command":{"action":"create","source":"topic","title":"T","draft":true}}),
            ),
            (
                "pr create --source topic --title T",
                json!({"command":{"action":"create","source":"topic","title":"T"}}),
            ),
            (
                "pr ready 7",
                json!({"number":7,"command":{"action":"ready"}}),
            ),
            (
                "pr ready 7 --undo",
                json!({"number":7,"command":{"action":"convert_to_draft"}}),
            ),
            (
                "pr edit 7 --title New",
                json!({"number":7,"command":{"action":"edit","title":"New"}}),
            ),
            (
                "pr reviewer add 7 bob@example.test",
                json!({"number":7,"command":{"action":"request_reviewer","reviewer":"bob@example.test"}}),
            ),
            (
                "pr reviewer rm 7 user_bob",
                json!({"number":7,"command":{"action":"remove_reviewer","reviewer":"user_bob"}}),
            ),
        ] {
            assert_eq!(parse(line).unwrap(), expected, "{line}");
        }
        let merge = parse("pr merge 7 --revision r --strategy squash --delete-branch").unwrap();
        assert_eq!(merge["command"]["delete_source_branch"], true);
        assert!(parse("pr edit 7").is_err());
    }

    #[test]
    fn refuses_redirects_and_never_treats_an_interrupted_merge_as_success() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        for reply in [
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /wrong\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
            "",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!(
                "http://{}/repo.git/gitfacet/pulls",
                listener.local_addr().unwrap()
            );
            let worker = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = [0u8; 2048];
                let n = socket.read(&mut bytes).unwrap();
                assert!(bytes[..n].starts_with(b"POST /repo.git/gitfacet/pulls "));
                socket.write_all(reply.as_bytes()).unwrap();
                drop(socket);
                listener.set_nonblocking(true).unwrap();
                std::thread::sleep(Duration::from_millis(100));
                assert!(listener.accept().is_err(), "unexpected retry or redirect");
            });
            assert!(send(&url, "fixture", &json!({"command":{"action":"merge"}})).is_err());
            worker.join().unwrap();
        }
    }
}
