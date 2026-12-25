//! `gfct auth signup` and `gfct auth login --otp`: sign in with a code sent by email, on a machine
//! without a browser.
//!
//! The web app returns a token for its control-plane API only (see `api`), valid for an hour. It is
//! not a Git credential: reading repositories still takes `gfct auth login`, with a browser or
//! `--device`.

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::Method;
use serde_json::{json, Value};

use crate::api::{self, Refusal};
use crate::login::{
    confirm_first_login, http, logged_in_message, sanitize, LoginArgs, ResourceMetadata,
};
use crate::store::{self, Host, Store};

/// The server gives up on a code after three wrong tries.
const MAX_TRIES: usize = 3;

#[derive(clap::Args)]
pub struct SignupArgs {
    /// Gateway or web address (e.g. https://git.acme.test).
    #[arg(long)]
    pub url: String,
    /// Your email address: the code is sent there.
    #[arg(long)]
    pub email: String,
    /// Your name, as teammates will see it.
    #[arg(long)]
    pub name: Option<String>,
    /// Read the emailed code from standard input.
    #[arg(long)]
    pub code_stdin: bool,
    /// Address of the web API, if the gateway does not lead to it (else GF_API_URL).
    #[arg(long)]
    pub api_url: Option<String>,
    /// Name of the profile to save (your email by default).
    #[arg(long, short = 'p')]
    pub profile: Option<String>,
    /// Accept a first login to this gateway without prompting (automation).
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
}

struct Request {
    mode: &'static str,
    url: String,
    email: String,
    name: Option<String>,
    code_stdin: bool,
    api_url: Option<String>,
    profile: Option<String>,
    yes: bool,
}

pub fn signup(args: SignupArgs) -> Result<ExitCode> {
    run(
        args.json,
        Request {
            mode: "signup",
            url: args.url,
            email: args.email,
            name: args.name,
            code_stdin: args.code_stdin,
            api_url: args.api_url,
            profile: args.profile,
            yes: args.yes,
        },
    )
}

pub fn login(args: LoginArgs) -> Result<ExitCode> {
    run(
        args.json,
        Request {
            mode: "signin",
            url: args.url,
            email: args.email.context("--otp needs --email")?,
            name: None,
            code_stdin: args.code_stdin,
            api_url: args.api_url,
            profile: args.profile,
            yes: args.yes,
        },
    )
}

fn run(json: bool, request: Request) -> Result<ExitCode> {
    api::finish(json, sign_in(&request), |done| {
        let field = |key| api::text(done, key);
        println!(
            "{}",
            logged_in_message(
                &field("api_url"),
                &field("profile"),
                done["user"]["email"].as_str()
            )
        );
        if done["scope"] == "onboarding" {
            println!("You are in no workspace yet: see `gfct invitation list`, or run `gfct workspace create` once a GitFacet admin has approved your account.");
        }
        println!(
            "This sign-in lasts an hour. For Git access, run `gfct auth login --url {}`.",
            field("gateway")
        );
    })
}

/// Web origin behind `origin`: the one its issuer lives on for a gateway, itself for the web app,
/// which publishes no such document.
fn discover(client: &Client, origin: &str) -> Result<String> {
    let url = format!("{origin}/.well-known/oauth-protected-resource");
    let response = client
        .get(&url)
        .send()
        .with_context(|| format!("{origin} is unreachable"))?;
    let status = response.status();
    if status.is_server_error() {
        bail!("discovery {url}: HTTP {status}");
    }
    let issuer = status
        .is_success()
        .then(|| response.json::<ResourceMetadata>().ok())
        .flatten()
        .and_then(|m| m.authorization_servers.into_iter().next());
    match issuer {
        None => Ok(origin.to_string()),
        Some(issuer) => api::origin_of_issuer(&issuer).with_context(|| {
            format!(
                "{origin} signs people in with {}, not with GitFacet: no code can be sent",
                sanitize(&issuer)
            )
        }),
    }
}

fn read_code(prompt: bool) -> Result<String> {
    if prompt {
        eprint!("Code: ");
        let _ = io::stderr().flush();
    }
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let code = line.trim();
    if code.is_empty() {
        bail!("no code given");
    }
    Ok(code.to_string())
}

fn sign_in(request: &Request) -> Result<Value> {
    if let Some(profile) = &request.profile {
        if !store::valid_profile_name(profile) {
            bail!("invalid profile name: must be 1..=64 characters with no whitespace or control characters");
        }
    }
    // Before a code is sent: it could not be typed.
    let interactive = !request.code_stdin;
    if interactive && !io::stdin().is_terminal() {
        bail!("no terminal to ask for the code; pass it on standard input with --code-stdin");
    }
    let origin = store::origin(&request.url)?;
    let client = http()?;
    let known = {
        let _lock = Store::lock()?;
        Store::load()?.hosts.contains_key(&origin)
    };
    let api = match api::explicit_origin(request.api_url.as_deref())? {
        Some(api) => api,
        None => {
            let api = discover(&client, &origin)?;
            // The gateway chose where the code goes: same rule as for a browser sign-in.
            if api != origin && !known {
                confirm_first_login(&origin, &api, request.yes)?;
            }
            api
        }
    };

    let mut start = json!({ "email": request.email, "mode": request.mode });
    if let Some(name) = &request.name {
        start["name"] = json!(name);
    }
    let post =
        |path: &str, body: &Value| api::send(&client, &api, Method::POST, path, None, Some(body));
    post("/auth/otp/start", &start)?;
    eprintln!("A 6-digit code was sent to {}.", sanitize(&request.email));

    let mut tries = 0;
    let answer = loop {
        tries += 1;
        let mut verify = json!({ "email": request.email, "code": read_code(interactive)? });
        if let Some(name) = &request.name {
            verify["name"] = json!(name);
        }
        match post("/auth/otp/verify", &verify) {
            Err(e) if interactive && tries < MAX_TRIES && mistyped(&e) => {
                eprintln!("gfct: {e:#}");
            }
            other => break other?,
        }
    };
    save(request, &origin, &api, &answer)
}

fn mistyped(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Refusal>()
        .is_some_and(|r| matches!(r.error.as_str(), "invalid_code" | "invalid_request"))
}

/// Stores the token and returns what may be printed: everything but the token.
fn save(request: &Request, origin: &str, api: &str, answer: &Value) -> Result<Value> {
    let token = answer["access_token"]
        .as_str()
        .context("the server returned no token")?;
    let exp = api::token_expiry(token, api)?;
    let user = &answer["user"];
    let email = user["email"].as_str().unwrap_or(&request.email);

    let _lock = Store::lock()?;
    let mut st = Store::load()?;
    let entry = st.hosts.entry(origin.to_string()).or_default();
    // Already signed in to Git as this person: keep those credentials, under the same profile.
    let same_person = |name: &String| {
        entry.profiles.get(name).filter(|h| {
            !h.client_credentials
                && h.email.as_deref() == Some(email)
                && api::origin_of_host(h).as_deref() == Some(api)
        })
    };
    let name = request.profile.clone().unwrap_or_else(|| {
        let mut names = entry.active.iter().chain(entry.profiles.keys());
        names
            .find(|name| same_person(name).is_some())
            .cloned()
            .unwrap_or_else(|| store::default_profile_name(Some(email)))
    });
    let host = Host {
        api_url: Some(api.to_string()),
        api_token: Some(token.to_string()),
        api_token_exp: Some(exp),
        ..same_person(&name).cloned().unwrap_or_else(|| Host {
            issuer: format!("{api}/api/auth"),
            client_id: "gfct".into(),
            token_endpoint: format!("{api}/api/auth/oauth2/token"),
            email: Some(email.to_string()),
            ..Host::default()
        })
    };
    entry.profiles.insert(name.clone(), host);
    entry.active = Some(name.clone());
    st.save()?;
    Ok(json!({
        "gateway": origin,
        "api_url": api,
        "profile": name,
        "scope": answer["scope"],
        "expires_at": answer["expires_at"],
        "user": { "id": user["id"], "email": email, "name": user["name"] },
    }))
}
