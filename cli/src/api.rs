//! Client of the web app's control-plane API (`<web origin>/api/v1`), used by `gfct workspace`,
//! `gfct invitation`, `gfct member`, `gfct repo`, `gfct runner`, `gfct webhook`, `gfct audit-log`
//! and `gfct service-account`.
//!
//! The API takes its own token (`aud` = `<web origin>/api/v1`), never the Git one. A profile signed
//! in with a browser gets it from its refresh token (RFC 8707 `resource`); one signed in with an
//! emailed code (`otp`) received it directly and signs in again when it expires.
//!
//! Guardrails: https required outside loopback, no redirect followed, a token is only sent to the
//! origin it was made for, and no token is ever printed.

use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client, Response};
use reqwest::Method;
use serde_json::{json, Value};

use crate::credential::REFRESH_MARGIN;
use crate::login::{aud_contains, check_https, decode_claims, http, now, refresh, sanitize};
use crate::store::{self, Host, HostEntry, Store};

pub const API_URL_VAR: &str = "GF_API_URL";
const PROFILE_VAR: &str = "GF_PROFILE";

#[derive(clap::Args)]
pub struct ApiArgs {
    /// Gateway or web address you signed in to (needed only when there are several).
    #[arg(long, global = true)]
    pub url: Option<String>,
    /// Address of the web API, if the profile does not lead to it (else GF_API_URL).
    #[arg(long, global = true)]
    pub api_url: Option<String>,
    /// Profile to act as (else GF_PROFILE, else the active one).
    #[arg(long, short = 'p', global = true)]
    pub profile: Option<String>,
    /// Print the API's answer as JSON.
    #[arg(long, global = true)]
    pub json: bool,
}

pub fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// API origin given with `--api-url`, else `GF_API_URL`.
pub fn explicit_origin(flag: Option<&str>) -> Result<Option<String>> {
    flag.map(str::to_string)
        .or_else(|| env_value(API_URL_VAR))
        .map(|url| store::origin(&url).context("API URL"))
        .transpose()
}

/// Web origin behind a GitFacet issuer (`https://app.example/api/auth`); `None` for any other issuer.
pub fn origin_of_issuer(issuer: &str) -> Option<String> {
    let web = issuer.trim_end_matches('/').strip_suffix("/api/auth")?;
    store::origin(web).ok()
}

/// API origin of a stored profile.
pub fn origin_of_host(host: &Host) -> Option<String> {
    match &host.api_url {
        Some(url) => store::origin(url).ok(),
        None => origin_of_issuer(&host.issuer),
    }
}

/// `aud` of the API's tokens, and base of its routes.
pub fn resource(api: &str) -> String {
    format!("{api}/api/v1")
}

/// Expiry of a token made for `api`; refuses any other token.
pub fn token_expiry(token: &str, api: &str) -> Result<i64> {
    let expected = resource(api);
    let claims = decode_claims(token)
        .ok()
        .filter(|c| aud_contains(&c.aud, &expected))
        .with_context(|| format!("the server did not return a token for {expected}"))?;
    claims
        .exp
        .filter(|exp| *exp > now())
        .context("the server returned an expired token")
}

/// Gateway and profile to act as. `--url` and the API origin both narrow the choice.
fn select(st: &Store, args: &ApiArgs, api: Option<&str>) -> Result<(String, String)> {
    let url = args.url.as_deref().map(store::origin).transpose()?;
    let profile = args.profile.clone().or_else(|| env_value(PROFILE_VAR));
    let leads_to = |entry: &HostEntry, origin: &str| {
        let mut hosts = entry.profiles.values();
        hosts.any(|h| origin_of_host(h).as_deref() == Some(origin))
    };
    let mut found: Vec<(&String, &HostEntry)> = st.hosts.iter().collect();
    match (&url, api) {
        // The address of a known gateway wins over a web address that several gateways may share.
        (Some(url), _) if st.hosts.contains_key(url) => found.retain(|(origin, _)| *origin == url),
        (Some(url), _) => found.retain(|(_, entry)| leads_to(entry, url)),
        (None, Some(api)) if found.iter().any(|(_, entry)| leads_to(entry, api)) => {
            found.retain(|(_, entry)| leads_to(entry, api))
        }
        (None, _) => {}
    }
    if let Some(profile) = &profile {
        found.retain(|(_, entry)| entry.profiles.contains_key(profile));
    }
    let (origin, entry) = match found.as_slice() {
        [one] => one,
        [] => bail!(
            "not signed in{}{}; run `gfct auth login --url <gateway>`, or add --otp --email <email> without a browser",
            url.map(|u| format!(" to {u}")).unwrap_or_default(),
            profile.map(|p| format!(" as profile {}", sanitize(&p))).unwrap_or_default(),
        ),
        several => bail!(
            "several gateways are configured: {}; specify --url",
            several.iter().map(|(o, _)| o.as_str()).collect::<Vec<_>>().join(", ")
        ),
    };
    let profile = profile
        .or_else(|| entry.active.clone())
        .filter(|p| entry.profiles.contains_key(p))
        .with_context(|| format!("no active profile for {origin}; specify --profile"))?;
    Ok((origin.to_string(), profile))
}

/// A token for `api`, renewed when needed. The caller holds the store lock: a refresh token works
/// once, so its replacement must be saved before anyone else reads it.
fn access_token(st: &mut Store, origin: &str, profile: &str, api: &str) -> Result<String> {
    let host = st
        .hosts
        .get_mut(origin)
        .and_then(|entry| entry.profiles.get_mut(profile))
        .context("profile unavailable")?;
    if host.client_credentials {
        bail!("profile {} is a service account: workspaces are managed by people. Sign in with `gfct auth login`", sanitize(profile));
    }
    // Without a refresh token, use this one to its last second.
    let margin = if host.refresh_token.is_some() {
        REFRESH_MARGIN
    } else {
        0
    };
    if host.api_token_exp.is_some_and(|exp| exp > now() + margin)
        && host.api_url.as_deref() == Some(api)
    {
        if let Some(token) = &host.api_token {
            return Ok(token.clone());
        }
    }
    if host.refresh_token.is_none() {
        bail!(
            "your sign-in to {api} has expired; run `gfct auth login --otp --url {origin} --email {}`",
            sanitize(host.email.as_deref().unwrap_or("<email>"))
        );
    }
    let tokens = refresh(host, Some(&resource(api))).with_context(|| {
        format!("could not get access to {api}; if this persists, sign in again with `gfct auth login --url {origin}`")
    })?;
    if tokens.refresh_token.is_some() {
        host.refresh_token = tokens.refresh_token;
    }
    // Missing: the stored one still opens Git.
    if tokens.id_token.is_some() {
        host.id_token = tokens.id_token;
    }
    let renewed = tokens
        .access_token
        .context("the issuer returned no access token")
        .and_then(|token| Ok((token_expiry(&token, api)?, token)));
    if let Ok((exp, token)) = &renewed {
        host.api_url = Some(api.to_string());
        host.api_token = Some(token.clone());
        host.api_token_exp = Some(*exp);
    }
    st.save()?;
    Ok(renewed?.1)
}

/// The API as seen by one signed-in person.
pub struct Session {
    client: Client,
    api: String,
    token: String,
    /// Where `token` is stored.
    origin: String,
    profile: String,
}

impl Session {
    pub fn open(args: &ApiArgs) -> Result<Self> {
        let explicit = explicit_origin(args.api_url.as_deref())?;
        let _lock = Store::lock()?;
        let mut st = Store::load()?;
        let (origin, profile) = select(&st, args, explicit.as_deref())?;
        let api = explicit
            .or_else(|| origin_of_host(&st.hosts[&origin].profiles[&profile]))
            .with_context(|| {
                format!("the web API behind {origin} is unknown; specify --api-url")
            })?;
        let token = access_token(&mut st, &origin, &profile, &api)?;
        Ok(Self {
            client: http()?,
            api,
            token,
            origin,
            profile,
        })
    }

    /// Calls `/api/v1<path>`. The caller encodes what it puts in `path`.
    pub fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let token = Some(self.token.as_str());
        let mut answer = send(&self.client, &self.api, method, path, token, body)?;
        // Someone who just got their first workspace receives a token with full access. Taken out
        // here, whatever the command, so that it can never be printed.
        if let Some(auth) = answer.as_object_mut().and_then(|a| a.remove("auth")) {
            // The workspace is theirs already: failing now would read as a refusal.
            if let Err(e) = self.upgrade(&auth) {
                eprintln!("gfct: done, but sign in again to manage the workspace: {e:#}");
            }
        }
        Ok(answer)
    }

    /// Downloads a CSV file: its text, and the cursor of the next page if there is one.
    pub fn csv(&self, path: &str) -> Result<(String, Option<String>)> {
        let token = Some(self.token.as_str());
        let response = request(&self.client, &self.api, Method::GET, path, token, None)?;
        if header(&response, "content-type").is_none_or(|t| !t.starts_with("text/csv")) {
            bail!("unreadable answer from {}: expected a CSV file", self.api);
        }
        let next = header(&response, "x-gitfacet-next-cursor");
        Ok((response.text().context("incomplete CSV file")?, next))
    }

    /// Stores the token of an `auth` object in place of the one this session used.
    fn upgrade(&self, auth: &Value) -> Result<()> {
        let token = auth["access_token"]
            .as_str()
            .context("the server returned no token")?;
        let exp = token_expiry(token, &self.api)?;
        let _lock = Store::lock()?;
        let mut st = Store::load()?;
        let host = st
            .hosts
            .get_mut(&self.origin)
            .and_then(|entry| entry.profiles.get_mut(&self.profile))
            // Another command may have signed this profile out, or in as someone else.
            .filter(|host| host.api_token.as_deref() == Some(self.token.as_str()))
            .context("this profile has changed in the meantime")?;
        host.api_token = Some(token.to_string());
        host.api_token_exp = Some(exp);
        st.save()
    }
}

/// An error answer of the API.
#[derive(Debug)]
pub struct Refusal {
    pub error: String,
    message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    fn new(status: reqwest::StatusCode, body: &Value, retry_after: Option<&str>) -> Self {
        let text = |key: &str| body[key].as_str().map(sanitize);
        let error = text("error").unwrap_or_else(|| format!("http_{}", status.as_u16()));
        let message = text("message").unwrap_or_else(|| match error.as_str() {
            "unauthorized" => "the server refused this sign-in; sign in again".into(),
            "not_found" => "not found, or not visible to you".into(),
            "not_admin" => "only an admin of this workspace can do that".into(),
            "address_blocked" => "webhooks cannot be sent to a private or local address".into(),
            "invalid_url" => {
                "the webhook address must be a public https:// URL without credentials".into()
            }
            "too_many_webhooks" => {
                "this workspace has reached its webhook limit; delete one first".into()
            }
            "invalid_request" => {
                "the server refused these values; check the names, ids and dates".into()
            }
            // The web app asks for a browser session on any address its API does not have.
            "unauthenticated" => {
                "this server does not offer that command, or a name or id is malformed".into()
            }
            "forbidden" => "you cannot create a workspace: that takes an enrollment".into(),
            "slug_taken" => "that handle is already taken".into(),
            "invalid_slug" => format!(
                "invalid handle ({})",
                text("reason").unwrap_or_default().replace('_', " ")
            ),
            "slow_down" => format!(
                "too many attempts; retry in {} s",
                sanitize(retry_after.unwrap_or("60"))
            ),
            "own_role" => "you cannot change your own role; ask another admin".into(),
            "own_membership" => "you cannot remove yourself; ask another admin".into(),
            "owner" => "the owner of the workspace can be neither removed nor demoted".into(),
            "no_email" => "give at least one email address".into(),
            "invalid_email" => format!(
                "invalid email address: {}",
                texts(body, "invalid").join(", ")
            ),
            "too_many" => format!("too many addresses at once (at most {})", body["max"]),
            "not_ready" => "this repository is not ready yet".into(),
            "unavailable" => match retry_after {
                Some(delay) => format!("unavailable for now; retry in {} s", sanitize(delay)),
                None => "unavailable for now; retry later".into(),
            },
            other => format!("the server answered {} ({other})", status.as_u16()),
        });
        Self { error, message }
    }
}

fn header(response: &Response, name: &str) -> Option<String> {
    let value = response.headers().get(name)?;
    value.to_str().ok().map(str::to_string)
}

/// Sends a request and turns an error answer into a `Refusal`.
fn request(
    client: &Client,
    api: &str,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Result<Response> {
    let url = format!("{}{path}", resource(api));
    check_https(&url, "API URL")?;
    let mut request = client.request(method, &url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request
        .send()
        .with_context(|| format!("{api} is unreachable"))?;
    let status = response.status();
    if status.is_redirection() {
        bail!("{api} answered with a redirect: refused");
    }
    if !status.is_success() {
        let retry_after = header(&response, "retry-after");
        let body = response.json::<Value>().unwrap_or_default();
        return Err(Refusal::new(status, &body, retry_after.as_deref()).into());
    }
    Ok(response)
}

pub fn send(
    client: &Client,
    api: &str,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Result<Value> {
    request(client, api, method, path, token, body)?
        .json::<Value>()
        .ok()
        .filter(Value::is_object)
        .with_context(|| format!("unreadable answer from {api}: is it a GitFacet web address?"))
}

/// Ends a command. With `--json`: the result, or an `error` object, always on standard output.
pub fn finish(json: bool, result: Result<Value>, print: impl FnOnce(&Value)) -> Result<ExitCode> {
    match result {
        Ok(value) if json => println!("{value}"),
        Ok(value) => print(&value),
        Err(e) if json => {
            let error = e
                .downcast_ref::<Refusal>()
                .map_or("failed", |r| r.error.as_str());
            println!("{}", json!({ "error": error, "message": format!("{e:#}") }));
            return Ok(ExitCode::FAILURE);
        }
        Err(e) => return Err(e),
    }
    Ok(ExitCode::SUCCESS)
}

/// A text field of an answer, safe for a terminal.
pub fn text(value: &Value, key: &str) -> String {
    value[key]
        .as_str()
        .map(sanitize)
        .unwrap_or_else(|| "-".into())
}

/// A list of texts of an answer, each safe for a terminal.
pub fn texts(value: &Value, key: &str) -> Vec<String> {
    let items = value[key].as_array().into_iter().flatten();
    items
        .filter_map(|item| item.as_str().map(sanitize))
        .collect()
}

/// One call as the person `api` selects.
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
