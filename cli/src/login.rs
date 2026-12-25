//! `gfct auth login --url <gateway>`: OIDC sign-in (authorization code + PKCE).
//!
//! With a client ID and secret (`--client-id` / `--client-secret`, or `GITFACET_CLIENT_ID` /
//! `GITFACET_CLIENT_SECRET`), signs in as a service account instead: see `client_credentials`.
//!
//! 1. RFC 9728 discovery on the gateway (`/.well-known/oauth-protected-resource`):
//!    OIDC issuer and CLI OAuth client (`--issuer`, `--oidc-client-id` override it).
//! 2. OIDC discovery on the issuer, browser sign-in, callback on
//!    `http://127.0.0.1:<port>/callback`, code exchange with the PKCE verifier.
//! 3. ID token (and refresh token) stored for this gateway only;
//!    git configured to call `gfct auth git-credential` and apply domain-scoped
//!    `pull.rebase`, `rebase.autoStash` and `alias.sync` for this address only.
//!
//! Guardrails: no HTTP redirects followed, https required outside loopback,
//! issuer endpoints tied to its origin, first login to a gateway confirmed,
//! local listener ignores (400) any request that is not the matching callback.

use std::io::{IsTerminal, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::store::{self, Host, HostEntry, Store};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
/// Read timeout for a request on the local callback listener.
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum bytes read from a request on the local callback listener.
const CALLBACK_MAX_BYTES: usize = 8 * 1024;
/// Maximum length of text coming from the browser or issuer after sanitization.
const MAX_FOREIGN_TEXT: usize = 200;
const GOOGLE_ISSUER: &str = "https://accounts.google.com";

/// Known issuers whose token endpoint lives on a different origin than the issuer.
const KNOWN_TOKEN_ORIGINS: &[(&str, &str)] = &[(GOOGLE_ISSUER, "https://oauth2.googleapis.com")];

#[derive(clap::Args)]
pub struct LoginArgs {
    /// Gateway URL (e.g. https://git.acme.test).
    #[arg(long)]
    pub url: String,
    /// Named profile to activate for this gateway.
    #[arg(long, short = 'p')]
    pub profile: Option<String>,
    /// OIDC issuer, if the gateway does not advertise it.
    #[arg(long)]
    pub issuer: Option<String>,
    /// Public OAuth client for the browser sign-in, if the gateway does not advertise it.
    #[arg(long)]
    pub oidc_client_id: Option<String>,
    /// Secret for a "desktop application" OAuth client (non-confidential, e.g. Google).
    #[arg(long)]
    pub oidc_client_secret: Option<String>,
    /// Service account client ID (else GITFACET_CLIENT_ID). With a secret: no browser.
    #[arg(long)]
    pub client_id: Option<String>,
    /// Service account client secret (else GITFACET_CLIENT_SECRET, preferred: kept out of shell history).
    #[arg(long)]
    pub client_secret: Option<String>,
    /// Local port for the login callback (0: chosen by the OS).
    #[arg(long, default_value_t = 0)]
    pub callback_port: u16,
    /// Use the RFC 8628 OIDC device authorization flow.
    #[arg(long, conflicts_with = "callback_port")]
    pub device: bool,
    /// Sign in with a code sent by email, without a browser. Gives access to `gfct workspace`,
    /// `gfct invitation` and `gfct admin` for an hour, not to Git.
    #[arg(long, requires = "email", conflicts_with_all = ["device", "issuer", "oidc_client_id", "oidc_client_secret", "client_id", "client_secret"])]
    pub otp: bool,
    /// Email address to send the code to (with --otp).
    #[arg(long, requires = "otp")]
    pub email: Option<String>,
    /// Read the emailed code from standard input (with --otp).
    #[arg(long, requires = "otp")]
    pub code_stdin: bool,
    /// Address of the web API, if the gateway does not lead to it (with --otp; else GF_API_URL).
    #[arg(long, requires = "otp")]
    pub api_url: Option<String>,
    /// Print the result as JSON (with --otp).
    #[arg(long, requires = "otp")]
    pub json: bool,
    /// Print the login URL without opening the browser.
    #[arg(long)]
    pub no_browser: bool,
    /// Do not modify global git configuration.
    #[arg(long)]
    pub skip_git_config: bool,
    /// Accept a first login to this gateway without prompting (automation).
    #[arg(long, short = 'y')]
    pub yes: bool,
}

fn profile_name(explicit: Option<&str>, email: Option<&str>) -> Result<String> {
    match explicit {
        Some(name) => {
            if !store::valid_profile_name(name) {
                bail!("invalid profile name: must be 1..=64 characters with no whitespace or control characters")
            }
            Ok(name.to_string())
        }
        None => Ok(store::default_profile_name(email)),
    }
}

/// RFC 9728 metadata advertised by the gateway.
#[derive(Deserialize, Default)]
pub(crate) struct ResourceMetadata {
    #[serde(default)]
    pub(crate) authorization_servers: Vec<String>,
    gitfacet_cli_client_id: Option<String>,
    gitfacet_cli_client_secret: Option<String>,
    #[serde(default)]
    gitfacet_token_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    device_authorization_endpoint: Option<String>,
}

#[derive(Deserialize)]
pub struct TokenResponse {
    /// Read only when a `resource` was asked for: a login needs the ID token.
    pub access_token: Option<String>,
    pub id_token: Option<String>,
    pub refresh_token: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct IdClaims {
    #[serde(default)]
    pub iss: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub nonce: Option<String>,
    #[serde(default)]
    pub exp: Option<i64>,
    #[serde(default)]
    pub aud: Option<serde_json::Value>,
}

/// CLI HTTP client: no redirects followed (any 30x is an error). Trusted root CAs are the
/// bundled public roots and system roots, or the file pointed to by `SSL_CERT_FILE` if set.
pub fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("gfct/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_b64(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("randomness unavailable: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Constant-time comparison (for equal lengths).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Success line of a browser or device login. The profile is named after the email by default:
/// it is only mentioned when it differs, so the line doesn't say the same address twice.
pub fn logged_in_message(origin: &str, profile: &str, email: Option<&str>) -> String {
    let origin = sanitize(origin);
    let profile = sanitize(profile);
    match email.map(sanitize) {
        Some(e) if e == profile => format!("✓ Logged in to {origin} as {e}"),
        Some(e) => format!("✓ Logged in to {origin} as {e} (profile {profile})"),
        None => format!("✓ Logged in to {origin} (profile {profile})"),
    }
}

/// External text (browser, issuer) made safe for terminal output:
/// control characters stripped, truncated to at most 200 characters.
pub fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_FOREIGN_TEXT)
        .collect();
    if s.chars().filter(|c| !c.is_control()).count() > MAX_FOREIGN_TEXT {
        out.push('…');
    }
    out
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Reads the payload of a JWT without verifying its signature. The CLI only receives an ID token
/// directly from the issuer over a direct TLS channel (no redirects) to its token endpoint:
/// the signature is verified by the gateway on every git request, not here.
pub fn decode_claims(jwt: &str) -> Result<IdClaims> {
    let payload = jwt.split('.').nth(1).context("malformed ID token")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .or_else(|_| URL_SAFE.decode(payload))
        .context("malformed ID token")?;
    serde_json::from_slice(&bytes).context("malformed ID token")
}

pub(crate) fn aud_contains(aud: &Option<serde_json::Value>, client_id: &str) -> bool {
    match aud {
        Some(serde_json::Value::String(s)) => s == client_id,
        Some(serde_json::Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(client_id)),
        _ => false,
    }
}

fn same_issuer(claimed: &str, issuer: &str) -> bool {
    let claimed = claimed.trim_end_matches('/');
    let issuer = issuer.trim_end_matches('/');
    // Google sometimes emits `iss` without a scheme.
    claimed == issuer || (issuer == GOOGLE_ISSUER && claimed == "accounts.google.com")
}

/// Checks on the ID token received from the issuer (after exchange or refresh):
/// `iss` == issuer, `exp` in the future, `aud` contains the client, `nonce` (login).
/// Signature not verified: see [`decode_claims`].
fn validate_claims(c: &IdClaims, issuer: &str, client_id: &str, nonce: Option<&str>) -> Result<()> {
    match c.iss.as_deref() {
        Some(iss) if same_issuer(iss, issuer) => {}
        Some(iss) => bail!(
            "ID token rejected: issued by {} instead of {issuer}",
            sanitize(iss)
        ),
        None => bail!("ID token rejected: missing issuer"),
    }
    match c.exp {
        Some(exp) if exp > now() => {}
        _ => bail!("ID token rejected: expired or missing expiration"),
    }
    if !aud_contains(&c.aud, client_id) {
        bail!("ID token rejected: intended for a different client than {client_id}");
    }
    if let Some(n) = nonce {
        if !c
            .nonce
            .as_deref()
            .is_some_and(|got| ct_eq(got.as_bytes(), n.as_bytes()))
        {
            bail!("ID token rejected: nonce mismatch");
        }
    }
    Ok(())
}

pub(crate) fn check_https(u: &str, what: &str) -> Result<()> {
    if !u.contains("://") {
        bail!("{what}: full URL expected: {}", sanitize(u));
    }
    store::origin(u).with_context(|| format!("{what}: {}", sanitize(u)))?;
    Ok(())
}

fn host_of(origin: &str) -> String {
    Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// An issuer endpoint (`authorization_endpoint`, `token_endpoint`) is accepted if it passes
/// `check_https` and:
/// - has the same origin as the issuer;
/// - or both issuer and endpoint are on loopback (test harnesses, development);
/// - or the endpoint is https and came from the discovery document served directly by the
///   issuer over TLS (`from_issuer_doc`);
/// - or it is a known pair (Google).
fn endpoint_allowed(issuer: &str, endpoint: &str, what: &str, from_issuer_doc: bool) -> Result<()> {
    check_https(endpoint, what)?;
    let iss = store::origin(issuer)?;
    let ep = store::origin(endpoint)?;
    if iss == ep {
        return Ok(());
    }
    if store::is_loopback(&host_of(&iss)) && store::is_loopback(&host_of(&ep)) {
        return Ok(());
    }
    if KNOWN_TOKEN_ORIGINS
        .iter()
        .any(|(i, e)| *i == iss.as_str() && *e == ep.as_str())
    {
        return Ok(());
    }
    if from_issuer_doc && ep.starts_with("https://") {
        return Ok(());
    }
    bail!(
        "{what} {} does not match issuer origin {issuer}",
        sanitize(endpoint)
    )
}

fn resource_metadata(
    client: &reqwest::blocking::Client,
    origin: &str,
) -> Result<Option<ResourceMetadata>> {
    let url = format!("{origin}/.well-known/oauth-protected-resource");
    let resp = client
        .get(&url)
        .send()
        .with_context(|| format!("gateway unreachable: {url}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        bail!("discovery {url}: HTTP {}", resp.status());
    }
    Ok(Some(
        resp.json()
            .with_context(|| format!("unreadable response: {url}"))?,
    ))
}

fn discovery(client: &reqwest::blocking::Client, issuer: &str) -> Result<Discovery> {
    check_https(issuer, "OIDC issuer")?;
    let url = format!("{issuer}/.well-known/openid-configuration");
    let resp = client
        .get(&url)
        .send()
        .with_context(|| format!("OIDC issuer unreachable: {url}"))?;
    if !resp.status().is_success() {
        bail!("OIDC issuer: {url}: HTTP {}", resp.status());
    }
    let d: Discovery = resp
        .json()
        .with_context(|| format!("unreadable OIDC discovery: {url}"))?;
    if d.issuer.trim_end_matches('/') != issuer {
        bail!(
            "issuer {issuer} advertises a different issuer: {}",
            sanitize(&d.issuer)
        );
    }
    endpoint_allowed(issuer, &d.issuer, "issuer", false)?;
    endpoint_allowed(
        issuer,
        &d.authorization_endpoint,
        "authorization_endpoint",
        true,
    )?;
    endpoint_allowed(issuer, &d.token_endpoint, "token_endpoint", true)?;
    if let Some(endpoint) = &d.device_authorization_endpoint {
        endpoint_allowed(issuer, endpoint, "device_authorization_endpoint", true)?;
    }
    Ok(d)
}

fn token_request(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse> {
    check_https(endpoint, "token_endpoint")?;
    let resp = client
        .post(endpoint)
        .form(form)
        .send()
        .with_context(|| format!("issuer unreachable: {endpoint}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        #[derive(Deserialize)]
        struct OAuthError {
            error: String,
            error_description: Option<String>,
        }
        return Err(match serde_json::from_str::<OAuthError>(&body) {
            Ok(e) => anyhow!(
                "issuer error: {}{}",
                sanitize(&e.error),
                e.error_description
                    .map(|d| format!(" ({})", sanitize(&d)))
                    .unwrap_or_default()
            ),
            Err(_) => anyhow!("issuer error: HTTP {status}"),
        });
    }
    serde_json::from_str(&body).context("unreadable issuer response")
}

#[derive(Deserialize)]
struct DeviceAuthorizationResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct DeviceOAuthError {
    error: String,
    error_description: Option<String>,
}

fn device_error(error: &str, description: Option<&str>) -> anyhow::Error {
    anyhow!(
        "issuer error: {}{}",
        sanitize(error),
        description
            .map(|d| format!(" ({})", sanitize(d)))
            .unwrap_or_default()
    )
}

fn device_interval(advertised: Option<u64>) -> Duration {
    // The debug/test environment override exists for deterministic fast local tests.
    // Release builds always honor the advertised interval clamped to RFC 8628's 1 s floor.
    #[cfg(debug_assertions)]
    if let Ok(ms) = std::env::var("GFCT_DEVICE_POLL_INTERVAL_MS") {
        if let Ok(ms) = ms.parse::<u64>() {
            return Duration::from_millis(ms.max(1));
        }
    }
    Duration::from_secs(advertised.unwrap_or(5).max(1))
}

fn device_authorization(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    client_id: &str,
    client_secret: Option<&str>,
    scope: &str,
) -> Result<DeviceAuthorizationResponse> {
    check_https(endpoint, "device_authorization_endpoint")?;
    let mut form = vec![("client_id", client_id), ("scope", scope)];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    let resp = client
        .post(endpoint)
        .form(&form)
        .send()
        .with_context(|| format!("issuer unreachable: {endpoint}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return match serde_json::from_str::<DeviceOAuthError>(&body) {
            Ok(e) => Err(device_error(&e.error, e.error_description.as_deref())),
            Err(_) => Err(anyhow!("issuer error: HTTP {status}")),
        };
    }
    if let Ok(e) = serde_json::from_str::<DeviceOAuthError>(&body) {
        if !e.error.is_empty() {
            return Err(device_error(&e.error, e.error_description.as_deref()));
        }
    }
    serde_json::from_str(&body).context("unreadable device authorization response")
}

fn poll_device_token(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    device_code: &str,
    client_id: &str,
    client_secret: Option<&str>,
    expires_in: u64,
    interval: Duration,
) -> Result<TokenResponse> {
    let deadline = Instant::now() + Duration::from_secs(expires_in).min(LOGIN_TIMEOUT);
    let mut interval = interval;
    loop {
        if Instant::now() >= deadline {
            bail!("device authorization expired before sign-in completed");
        }
        let mut form = vec![
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code),
            ("client_id", client_id),
        ];
        if let Some(secret) = client_secret {
            form.push(("client_secret", secret));
        }
        let resp = client
            .post(endpoint)
            .form(&form)
            .send()
            .with_context(|| format!("issuer unreachable: {endpoint}"))?;
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        if status.is_success() {
            if let Ok(e) = serde_json::from_str::<DeviceOAuthError>(&body) {
                if !e.error.is_empty() {
                    return Err(device_error(&e.error, e.error_description.as_deref()));
                }
            }
            return serde_json::from_str(&body).context("unreadable issuer response");
        }
        let oauth = serde_json::from_str::<DeviceOAuthError>(&body).ok();
        let error = oauth.as_ref().map(|e| e.error.as_str()).unwrap_or("");
        match error {
            "authorization_pending" => {}
            "slow_down" => {
                interval = interval.saturating_add(Duration::from_secs(5));
            }
            "access_denied" => bail!("device authorization denied"),
            "expired_token" => bail!("device authorization expired"),
            _ => {
                return Err(match oauth {
                    Some(e) => device_error(&e.error, e.error_description.as_deref()),
                    None => anyhow!("issuer error: HTTP {status}"),
                });
            }
        }
        std::thread::sleep(interval.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn run_device_flow(
    args: &LoginArgs,
    client: &reqwest::blocking::Client,
    origin: &str,
    issuer: &str,
    client_id: &str,
    client_secret: Option<String>,
    disco: &Discovery,
) -> Result<()> {
    let endpoint = disco
        .device_authorization_endpoint
        .as_deref()
        .context("issuer does not advertise device_authorization_endpoint")?;
    let scope = if issuer == GOOGLE_ISSUER {
        "openid email"
    } else {
        "openid email profile offline_access"
    };
    let device =
        device_authorization(client, endpoint, client_id, client_secret.as_deref(), scope)?;
    if device.expires_in == 0 {
        bail!("issuer returned an invalid device authorization lifetime");
    }
    check_https(&device.verification_uri, "verification_uri")?;
    let verification_uri = sanitize(&device.verification_uri);
    let verification_complete = device
        .verification_uri_complete
        .as_deref()
        .map(|uri| {
            check_https(uri, "verification_uri_complete")?;
            Ok::<_, anyhow::Error>(sanitize(uri))
        })
        .transpose()?;
    eprintln!(
        "To sign in to {}, enter code {} at {}",
        sanitize(origin),
        sanitize(&device.user_code),
        verification_uri
    );
    if let Some(uri) = verification_complete.as_deref() {
        eprintln!("Or open {}", uri);
    }
    if !args.no_browser {
        let open = verification_complete
            .as_deref()
            .unwrap_or(&verification_uri);
        if let Err(e) = open_browser(open) {
            eprintln!(
                "gfct: could not open browser ({})",
                sanitize(&format!("{e:#}"))
            );
        }
    }
    let tokens = poll_device_token(
        client,
        &disco.token_endpoint,
        &device.device_code,
        client_id,
        client_secret.as_deref(),
        device.expires_in,
        device_interval(device.interval),
    )?;
    let id_token = tokens
        .id_token
        .as_deref()
        .context("issuer did not return an ID token (missing openid scope?)")?;
    let claims = decode_claims(id_token)?;
    validate_claims(&claims, &disco.issuer, client_id, None)?;
    if tokens.refresh_token.is_none() {
        eprintln!("gfct: no refresh token received; you will need to log in again when the token expires (at most 1 h)");
    }
    let name = profile_name(args.profile.as_deref(), claims.email.as_deref())?;
    {
        let _lock = Store::lock()?;
        let mut st = Store::load()?;
        let entry = st
            .hosts
            .entry(origin.to_string())
            .or_insert_with(HostEntry::default);
        entry.profiles.insert(
            name.clone(),
            Host {
                issuer: issuer.to_string(),
                client_id: client_id.to_string(),
                client_secret,
                token_endpoint: disco.token_endpoint.clone(),
                id_token: Some(id_token.to_string()),
                refresh_token: tokens.refresh_token,
                email: claims.email.clone(),
                ..Host::default()
            },
        );
        entry.active = Some(name.clone());
        st.save()?;
    }
    if !args.skip_git_config {
        configure_git(origin)?;
    }
    eprintln!(
        "{}",
        logged_in_message(origin, &name, claims.email.as_deref())
    );
    if !args.skip_git_config {
        print_git_configured(origin);
    }
    Ok(())
}

/// Fresh ID token obtained using the refresh token. With `resource` (RFC 8707), the access token of
/// the response is made for that API, and the ID token may be missing. The refresh token may have been replaced: always save it.
pub fn refresh(host: &Host, resource: Option<&str>) -> Result<TokenResponse> {
    let refresh_token = host
        .refresh_token
        .as_deref()
        .context("no refresh token available")?;
    let client = http()?;
    // The stored token endpoint must use https (outside loopback) and be tied to the issuer:
    // same origin, or confirmed by fresh discovery from the issuer.
    check_https(&host.token_endpoint, "token_endpoint")?;
    if endpoint_allowed(&host.issuer, &host.token_endpoint, "token_endpoint", false).is_err() {
        let d = discovery(&client, &host.issuer)?;
        if d.token_endpoint != host.token_endpoint {
            bail!(
                "stored token_endpoint ({}) differs from the one advertised by {}",
                sanitize(&host.token_endpoint),
                host.issuer
            );
        }
    }
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", host.client_id.as_str()),
    ];
    if let Some(s) = &host.client_secret {
        form.push(("client_secret", s));
    }
    if let Some(resource) = resource {
        form.push(("resource", resource));
    }
    let t = token_request(&client, &host.token_endpoint, &form)?;
    match t.id_token.as_deref() {
        Some(id) => validate_claims(&decode_claims(id)?, &host.issuer, &host.client_id, None)?,
        // Optional on a refresh (OIDC Core 12.2): only Git needs one, not an API.
        None if resource.is_some() => {}
        None => bail!("issuer did not return an ID token"),
    }
    Ok(t)
}

/// D11 (SEC-08): first login to an unknown gateway must be confirmed.
/// `--yes` accepts; an interactive terminal prompts; without a terminal or `--yes`,
/// immediately fail (never block waiting for input that will never arrive).
pub(crate) fn confirm_first_login(origin: &str, issuer: &str, yes: bool) -> Result<()> {
    eprintln!("First login to this gateway:");
    eprintln!("  gateway : {}", sanitize(origin));
    eprintln!("  issuer  : {}", sanitize(issuer));
    if yes {
        return Ok(());
    }
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        bail!(
            "first login to {}: cannot confirm without a terminal; re-run with --yes if this is the right gateway",
            sanitize(origin)
        );
    }
    eprint!("Continue? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    stdin.read_line(&mut answer)?;
    if matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        bail!("login cancelled")
    }
}

pub fn run(args: LoginArgs) -> Result<()> {
    if let Some(profile) = args.profile.as_deref() {
        if !store::valid_profile_name(profile) {
            bail!("invalid profile name: must be 1..=64 characters with no whitespace or control characters");
        }
    }
    let origin = store::origin(&args.url)?;
    let client = http()?;

    // Service account: client ID and secret from the flags or the environment, no browser.
    let env = |k: &str| {
        std::env::var(k)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if let Some(creds) = crate::client_credentials::resolve(
        args.client_id.as_deref(),
        args.client_secret.as_deref(),
        env,
    )? {
        let meta = resource_metadata(&client, &origin)?.unwrap_or_default();
        return crate::client_credentials::login(
            &args,
            &origin,
            creds,
            meta.gitfacet_token_endpoint,
        );
    }

    // 1. Issuer and OAuth client: CLI flags, otherwise advertised by the gateway.
    let meta = match (&args.issuer, &args.oidc_client_id) {
        (Some(_), Some(_)) => ResourceMetadata::default(),
        _ => resource_metadata(&client, &origin)?.with_context(|| {
            format!(
                "{origin} does not advertise OIDC configuration; specify --issuer and --oidc-client-id"
            )
        })?,
    };
    let issuer = args
        .issuer
        .clone()
        .or_else(|| meta.authorization_servers.first().cloned())
        .context("no OIDC issuer advertised; specify --issuer")?
        .trim_end_matches('/')
        .to_string();
    check_https(&issuer, "OIDC issuer")?;
    let issuer = sanitize(&issuer);
    let client_id = args
        .oidc_client_id
        .clone()
        .or(meta.gitfacet_cli_client_id)
        .context("no CLI OAuth client advertised by the gateway; specify --oidc-client-id")?;
    let client_secret = args
        .oidc_client_secret
        .clone()
        .or(meta.gitfacet_cli_client_secret);

    let known = {
        let _lock = Store::lock()?;
        Store::load()?.hosts.contains_key(&origin)
    };
    if !known {
        confirm_first_login(&origin, &issuer, args.yes)?;
    }

    let disco = discovery(&client, &issuer)?;

    if args.device {
        return run_device_flow(
            &args,
            &client,
            &origin,
            &issuer,
            &client_id,
            client_secret,
            &disco,
        );
    }

    // 2. Browser sign-in, callback on loopback.
    let listener = match TcpListener::bind(("127.0.0.1", args.callback_port)) {
        Ok(listener) => listener,
        Err(e) if args.callback_port == 0 && disco.device_authorization_endpoint.is_some() => {
            eprintln!(
                "gfct: loopback callback unavailable ({e}); falling back to OIDC device flow"
            );
            return run_device_flow(
                &args,
                &client,
                &origin,
                &issuer,
                &client_id,
                client_secret,
                &disco,
            );
        }
        Err(e) => return Err(e).context("local port unavailable"),
    };
    let redirect_uri = format!(
        "http://127.0.0.1:{}/callback",
        listener.local_addr()?.port()
    );
    let verifier = random_b64(32)?;
    let state = random_b64(16)?;
    let nonce = random_b64(16)?;
    let mut auth = Url::parse(&disco.authorization_endpoint)?;
    {
        let mut q = auth.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &pkce_challenge(&verifier))
            .append_pair("code_challenge_method", "S256");
        if issuer == GOOGLE_ISSUER {
            // Google: no offline_access scope; refresh token requested via access_type=offline.
            q.append_pair("scope", "openid email")
                .append_pair("access_type", "offline")
                .append_pair("prompt", "consent");
        } else {
            q.append_pair("scope", "openid email profile offline_access");
        }
    }
    eprintln!(
        "Logging in to {} via {}",
        sanitize(&origin),
        sanitize(&issuer)
    );
    eprintln!("Open this URL in your browser if it does not open automatically:\n\n  {auth}\n");
    if !args.no_browser {
        if let Err(e) = open_browser(auth.as_str()) {
            eprintln!(
                "gfct: could not open browser ({})",
                sanitize(&format!("{e:#}"))
            );
            if disco.device_authorization_endpoint.is_some() {
                eprintln!("gfct: if browser login is unavailable, retry with --device");
            }
        }
    }
    let code = wait_for_code(&listener, &state, LOGIN_TIMEOUT)?;

    // 3. Exchange authorization code, validate token claims (gateway also verifies the signature).
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    if let Some(s) = &client_secret {
        form.push(("client_secret", s));
    }
    let tokens = token_request(&client, &disco.token_endpoint, &form)?;
    let id_token = tokens
        .id_token
        .context("issuer did not return an ID token (missing openid scope?)")?;
    let claims = decode_claims(&id_token)?;
    validate_claims(&claims, &disco.issuer, &client_id, Some(&nonce))?;
    if tokens.refresh_token.is_none() {
        eprintln!("gfct: no refresh token received; you will need to log in again when the token expires (at most 1 h)");
    }
    let name = profile_name(args.profile.as_deref(), claims.email.as_deref())?;

    {
        let _lock = Store::lock()?;
        let mut st = Store::load()?;
        let entry = st
            .hosts
            .entry(origin.clone())
            .or_insert_with(HostEntry::default);
        entry.profiles.insert(
            name.clone(),
            Host {
                issuer,
                client_id,
                client_secret,
                token_endpoint: disco.token_endpoint,
                id_token: Some(id_token),
                refresh_token: tokens.refresh_token,
                email: claims.email.clone(),
                ..Host::default()
            },
        );
        entry.active = Some(name.clone());
        st.save()?;
    }

    if !args.skip_git_config {
        configure_git(&origin)?;
    }
    eprintln!(
        "{}",
        logged_in_message(&origin, &name, claims.email.as_deref())
    );
    if !args.skip_git_config {
        print_git_configured(&origin);
    }
    Ok(())
}

fn open_browser(url: &str) -> Result<()> {
    let mut cmd = if let Some(b) = std::env::var("BROWSER")
        .ok()
        .filter(|b| !b.trim().is_empty())
    {
        let mut parts = b.split_whitespace();
        let mut c = Command::new(parts.next().unwrap());
        c.args(parts);
        c
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("launching browser")?;
    Ok(())
}

/// Waits for `GET /callback?state=…&code=…` until the timeout, and returns the code. Any other
/// request (malformed, unknown path, wrong or missing `state`, callback without code) gets 400
/// and waiting continues. Only an error callback carrying the right `state` stops waiting.
fn wait_for_code(listener: &TcpListener, state: &str, timeout: Duration) -> Result<String> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(result) = handle_callback(stream, state, deadline) {
                    return result;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
        if Instant::now() > deadline {
            bail!("login timed out after {} s", timeout.as_secs());
        }
    }
}

/// Reads at most 8 KiB until the end of headers; returns the `GET` request target, or `None`.
fn read_request_target(stream: &mut TcpStream, deadline: Instant) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let wait = CALLBACK_READ_TIMEOUT
        .min(remaining)
        .max(Duration::from_millis(10));
    stream.set_read_timeout(Some(wait)).ok()?;
    let started = Instant::now();
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() >= CALLBACK_MAX_BYTES || started.elapsed() > CALLBACK_READ_TIMEOUT {
            return None;
        }
        let room = (CALLBACK_MAX_BYTES - buf.len()).min(chunk.len());
        match stream.read(&mut chunk[..room]) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    }
    let text = std::str::from_utf8(&buf).ok()?;
    let line = text.split("\r\n").next()?;
    let mut parts = line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if method != "GET" || !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return None;
    }
    Some(target.to_string())
}

/// `None`: request rejected (400), keep waiting.
fn handle_callback(
    mut stream: TcpStream,
    state: &str,
    deadline: Instant,
) -> Option<Result<String>> {
    let Some(target) = read_request_target(&mut stream, deadline) else {
        respond(&mut stream, 400, "Invalid request.");
        return None;
    };
    let Ok(u) = Url::parse(&format!("http://127.0.0.1{target}")) else {
        respond(&mut stream, 400, "Invalid request.");
        return None;
    };
    if u.path() != "/callback" {
        respond(&mut stream, 400, "Invalid request.");
        return None;
    }
    let get = |k: &str| {
        u.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    // Check `state` first: without it, nothing from the request is read or displayed.
    let state_ok = get("state").is_some_and(|s| ct_eq(s.as_bytes(), state.as_bytes()));
    if !state_ok {
        respond(&mut stream, 400, "Login callback rejected (invalid state).");
        return None;
    }
    if let Some(err) = get("error") {
        let desc = get("error_description")
            .map(|d| format!(" ({})", sanitize(&d)))
            .unwrap_or_default();
        let e = anyhow!("login denied: {}{desc}", sanitize(&err));
        respond(&mut stream, 400, &format!("Login failed: {e}"));
        return Some(Err(e));
    }
    match get("code").filter(|c| !c.is_empty()) {
        Some(code) => {
            respond(
                &mut stream,
                200,
                "Login succeeded. You can close this window and return to your terminal.",
            );
            Some(Ok(code))
        }
        None => {
            respond(&mut stream, 400, "Login callback missing code.");
            None
        }
    }
}

fn respond(stream: &mut TcpStream, status: u16, msg: &str) {
    let reason = match status {
        200 => "OK",
        _ => "Bad Request",
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>GitFacet</title><p style=\"font-family:sans-serif;margin:4em auto;max-width:32em\">{}</p>",
        html_escape(msg)
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// Global git config key scoping a managed gitconfig file to repositories under `origin`.
pub(crate) fn include_if_key(origin: &str) -> String {
    format!("includeIf.hasconfig:remote.*.url:{origin}/**.path")
}

/// Prints the confirmation lines after [`configure_git`] succeeds.
pub fn print_git_configured(origin: &str) {
    let origin = sanitize(origin);
    eprintln!("✓ git uses gfct for {origin} credentials");
    eprintln!("✓ git enables pull.rebase and rebase.autoStash for {origin} repositories");
    eprintln!("✓ Run gfct sync (all local branches by default), or gfct sync --current --json for one branch in {origin} repositories");
}

fn git_config_path(path: &Path) -> Result<String> {
    let raw = path
        .to_str()
        .with_context(|| format!("non-UTF-8 git config path: {}", path.display()))?;
    if cfg!(windows) {
        Ok(raw.replace('\\', "/"))
    } else {
        Ok(raw.to_string())
    }
}

fn managed_gitconfig_contents(origin: &str) -> String {
    let safe_origin = origin.replace(['\r', '\n'], "");
    format!(
        "# Managed by gfct for {safe_origin}\n[pull]\n\trebase = true\n[rebase]\n\tautoStash = true\n[alias]\n\tsync = !gfct sync\n"
    )
}

/// Like `gh auth setup-git`: for this address only, clears inherited helpers then registers
/// `gfct`, and installs a domain-scoped gitconfig enabling `git sync` and pull rebasing with auto-stash
/// for repositories under `origin`. Tokens are never written into git configuration.
pub fn configure_git(origin: &str) -> Result<()> {
    let exe = std::env::current_exe().context("gfct executable path not found")?;
    let exe = exe.to_string_lossy();
    let helper = format!("!'{}' auth git-credential", exe.replace('\'', "'\\''"));
    let key = format!("credential.{origin}.helper");
    git(&["config", "--global", "--replace-all", &key, ""])?;
    git(&["config", "--global", "--add", &key, &helper])?;

    let config_dir = store::config_dir()?;
    store::ensure_dir(&config_dir)?;
    let managed_path = store::origin_gitconfig_path(origin)?;
    store::write_atomic(&managed_path, managed_gitconfig_contents(origin).as_bytes())?;

    let include_key = include_if_key(origin);
    let include_path = git_config_path(&managed_path)?;
    git(&[
        "config",
        "--global",
        "--replace-all",
        &include_key,
        &include_path,
    ])?;
    Ok(())
}

fn git(args: &[&str]) -> Result<()> {
    let st = Command::new("git")
        .args(args)
        .status()
        .context("git not found")?;
    if !st.success() {
        bail!("git {} failed", args.join(" "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_message_names_the_profile_only_when_it_differs_from_the_email() {
        let o = "https://git.example.test";
        assert_eq!(
            logged_in_message(o, "alice@example.test", Some("alice@example.test")),
            "✓ Logged in to https://git.example.test as alice@example.test"
        );
        assert_eq!(
            logged_in_message(o, "work", Some("alice@example.test")),
            "✓ Logged in to https://git.example.test as alice@example.test (profile work)"
        );
        assert_eq!(
            logged_in_message(o, "default", None),
            "✓ Logged in to https://git.example.test (profile default)"
        );
    }

    fn claims(json: &str) -> IdClaims {
        let payload = URL_SAFE_NO_PAD.encode(json);
        decode_claims(&format!("h.{payload}.s")).unwrap()
    }

    #[test]
    fn pkce_rfc7636_vector() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn claims_and_audience() {
        let c = claims(r#"{"email":"alice@acme.test","aud":["gfct"],"nonce":"n","exp":1}"#);
        assert_eq!(c.email.as_deref(), Some("alice@acme.test"));
        assert!(aud_contains(&c.aud, "gfct"));
        assert!(!aud_contains(&c.aud, "other"));
        assert!(decode_claims("not-a-jwt").is_err());
    }

    /// D6: iss, exp, aud, nonce validated after exchange.
    #[test]
    fn d6_validate_claims() {
        let exp = now() + 600;
        let iss = "https://idp.acme.test";
        let ok = claims(&format!(
            r#"{{"iss":"{iss}","aud":"gfct","nonce":"n1","exp":{exp}}}"#
        ));
        validate_claims(&ok, iss, "gfct", Some("n1")).unwrap();
        validate_claims(&ok, "https://idp.acme.test/", "gfct", None).unwrap();
        assert!(validate_claims(&ok, iss, "gfct", Some("n2")).is_err());
        assert!(validate_claims(&ok, iss, "other", Some("n1")).is_err());
        assert!(validate_claims(&ok, "https://evil.example", "gfct", None).is_err());
        let expired = claims(&format!(
            r#"{{"iss":"{iss}","aud":"gfct","exp":{}}}"#,
            now() - 1
        ));
        assert!(validate_claims(&expired, iss, "gfct", None).is_err());
        let no_iss = claims(&format!(r#"{{"aud":"gfct","exp":{exp}}}"#));
        assert!(validate_claims(&no_iss, iss, "gfct", None).is_err());
        let google = claims(&format!(
            r#"{{"iss":"accounts.google.com","aud":"gfct","exp":{exp}}}"#
        ));
        validate_claims(&google, GOOGLE_ISSUER, "gfct", None).unwrap();
    }

    /// D5: external text sanitized (control chars, length) and HTML fully escaped.
    #[test]
    fn d5_sanitize_and_escape() {
        assert_eq!(sanitize("a\u{1b}[31mb\nc\r\0d"), "a[31mbcd");
        let long = "x".repeat(500);
        let s = sanitize(&long);
        assert_eq!(s.chars().count(), MAX_FOREIGN_TEXT + 1);
        assert!(s.ends_with('…'));
        assert_eq!(sanitize("short"), "short");
        assert_eq!(
            html_escape(r#"<script>"x"&'y'</script>"#),
            "&lt;script&gt;&quot;x&quot;&amp;&#39;y&#39;&lt;/script&gt;"
        );
    }

    #[test]
    fn constant_time_eq() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }

    /// D7, D8, D9: https outside loopback, endpoints tied to issuer origin.
    #[test]
    fn d8_endpoint_origins() {
        let iss = "https://idp.acme.test";
        endpoint_allowed(iss, "https://idp.acme.test/oauth/token", "t", false).unwrap();
        // T-CLI-04: http on a non-local host rejected even if advertised by the issuer.
        assert!(endpoint_allowed(iss, "http://idp.acme.test/token", "t", true).is_err());
        assert!(endpoint_allowed(iss, "http://evil.example/token", "t", true).is_err());
        // Different https origin: accepted only if it came from the issuer's discovery document.
        endpoint_allowed(iss, "https://tokens.acme.test/token", "t", true).unwrap();
        assert!(endpoint_allowed(iss, "https://tokens.acme.test/token", "t", false).is_err());
        // Loopback (test harnesses): https issuer and http token endpoint on another port.
        endpoint_allowed(
            "https://127.0.0.1:4443",
            "http://127.0.0.1:4080/oauth/token",
            "t",
            false,
        )
        .unwrap();
        // Public issuer, loopback token endpoint: rejected.
        assert!(endpoint_allowed(iss, "http://127.0.0.1:4080/oauth/token", "t", true).is_err());
        assert!(endpoint_allowed(iss, "http://127.0.0.1:4080/oauth/token", "t", false).is_err());
        // Google: known pair.
        endpoint_allowed(
            GOOGLE_ISSUER,
            "https://oauth2.googleapis.com/token",
            "t",
            false,
        )
        .unwrap();
        assert!(endpoint_allowed(iss, "not-a-url", "t", true).is_err());
    }

    /// T-CLI-03: http gateway outside loopback rejected before any network call.
    #[test]
    fn t_cli_03_http_gateway_refused() {
        let err = run(LoginArgs {
            url: "http://example.test".into(),
            profile: None,
            issuer: None,
            oidc_client_id: None,
            oidc_client_secret: None,
            client_id: None,
            client_secret: None,
            callback_port: 0,
            device: false,
            otp: false,
            email: None,
            code_stdin: false,
            api_url: None,
            json: false,
            no_browser: true,
            skip_git_config: true,
            yes: true,
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("https required"), "{err:#}");
    }

    fn send(addr: std::net::SocketAddr, raw: &[u8]) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let _ = s.write_all(raw);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    /// D4 / T-CLI-02: wrong `state`, malformed request, unknown path, oversized -> 400 without
    /// aborting wait; matching callback afterwards -> success.
    #[test]
    fn d4_bad_requests_do_not_abort_login() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut statuses = Vec::new();
            for raw in [
                b"GET /callback?state=wrong&code=x HTTP/1.1\r\nHost: x\r\n\r\n".to_vec(),
                b"GET /callback?state=wrong&error=%1b%5b31m HTTP/1.1\r\n\r\n".to_vec(),
                b"nonsense\r\n\r\n".to_vec(),
                b"GET /favicon.ico HTTP/1.1\r\n\r\n".to_vec(),
                b"GET /callback?code=x HTTP/1.1\r\n\r\n".to_vec(),
                // 8 KiB without header terminator: rejected.
                format!(
                    "GET /callback?state=good&code=x HTTP/1.1\r\nX: {}",
                    "a".repeat(8192)
                )
                .into_bytes()[..CALLBACK_MAX_BYTES]
                    .to_vec(),
                b"GET /callback?state=good HTTP/1.1\r\n\r\n".to_vec(),
                b"GET /callback?state=good&code=c0de HTTP/1.1\r\nHost: x\r\n\r\n".to_vec(),
            ] {
                let resp = send(addr, &raw);
                statuses.push(resp.split(' ').nth(1).unwrap_or("").to_string());
            }
            statuses
        });
        let code = wait_for_code(&listener, "good", Duration::from_secs(60)).unwrap();
        assert_eq!(code, "c0de");
        let statuses = client.join().unwrap();
        assert_eq!(
            statuses,
            ["400", "400", "400", "400", "400", "400", "400", "200"]
        );
    }

    /// An error callback with the right `state` stops waiting; text is sanitized.
    #[test]
    fn d5_error_with_good_state_is_sanitized() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            send(
                addr,
                b"GET /callback?state=good&error=access_denied%1b%5b2J&error_description=%3Cb%3E%0Ahere HTTP/1.1\r\n\r\n",
            )
        });
        let err = wait_for_code(&listener, "good", Duration::from_secs(60)).unwrap_err();
        let msg = format!("{err:#}");
        assert!(!msg.chars().any(|c| c.is_control()), "{msg:?}");
        assert!(msg.contains("access_denied[2J"), "{msg}");
        let page = client.join().unwrap();
        assert!(page.starts_with("HTTP/1.1 400"));
        assert!(page.contains("&lt;b&gt;"), "{page}");
        assert!(!page.contains("<b>"), "{page}");
    }

    #[test]
    fn wait_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let err = wait_for_code(&listener, "s", Duration::from_millis(200)).unwrap_err();
        assert!(format!("{err}").contains("timed out"));
    }

    fn one_shot_json(status: u16, body: serde_json::Value) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let body = body.to_string();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let reason = if status == 200 { "OK" } else { "Bad Request" };
            write!(
                stream,
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let client = http().unwrap();
        let err = match poll_device_token(
            &client,
            &endpoint,
            "device-code",
            "gfct",
            None,
            5,
            Duration::from_millis(1),
        ) {
            Ok(_) => panic!("device polling unexpectedly succeeded"),
            Err(err) => err,
        };
        server.join().unwrap();
        format!("{err:#}")
    }

    #[test]
    fn device_denied_and_expired_errors_are_clean() {
        assert_eq!(
            one_shot_json(400, serde_json::json!({"error":"access_denied"})),
            "device authorization denied"
        );
        assert_eq!(
            one_shot_json(400, serde_json::json!({"error":"expired_token"})),
            "device authorization expired"
        );
    }

    #[test]
    fn device_requires_endpoint_and_https_verification_uri() {
        let args = LoginArgs {
            url: "http://127.0.0.1:9".into(),
            profile: None,
            issuer: None,
            oidc_client_id: None,
            oidc_client_secret: None,
            client_id: None,
            client_secret: None,
            callback_port: 0,
            device: true,
            otp: false,
            email: None,
            code_stdin: false,
            api_url: None,
            json: false,
            no_browser: true,
            skip_git_config: true,
            yes: true,
        };
        let disco = Discovery {
            issuer: "http://127.0.0.1:9".into(),
            authorization_endpoint: "http://127.0.0.1:9/authorize".into(),
            token_endpoint: "http://127.0.0.1:9/token".into(),
            device_authorization_endpoint: None,
        };
        let err = run_device_flow(
            &args,
            &http().unwrap(),
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            "gfct",
            None,
            &disco,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("device_authorization_endpoint"));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let body = serde_json::json!({
                "device_code":"device-code",
                "user_code":"ABCD",
                "verification_uri":"http://evil.example/verify",
                "expires_in":30
            })
            .to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let mut bad_verification = disco;
        bad_verification.device_authorization_endpoint = Some(endpoint);
        let err = run_device_flow(
            &args,
            &http().unwrap(),
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            "gfct",
            None,
            &bad_verification,
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(format!("{err:#}").contains("verification_uri"));
    }

    fn init_repo_with_origin(path: &Path, remote_url: &str) {
        std::fs::create_dir_all(path).unwrap();
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(path)
            .status()
            .unwrap();
        assert!(status.success());
        let status = Command::new("git")
            .args(["remote", "add", "origin", remote_url])
            .current_dir(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn git_config_get(repo: &Path, key: &str) -> Option<String> {
        let out = Command::new("git")
            .args(["config", "--get", key])
            .current_dir(repo)
            .output()
            .unwrap();
        if out.status.success() {
            Some(String::from_utf8(out.stdout).unwrap().trim().to_string())
        } else {
            None
        }
    }

    #[test]
    fn configure_git_scopes_pull_rebase_and_autostash_to_origin_and_is_idempotent() {
        let _lock = crate::store::tests::env_lock();
        let root = crate::store::tests::temp_config_dir("configure-git");
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("config");
        let _cfg = crate::store::tests::set_config_dir(&dir);
        let global_gitconfig = root.join("global.gitconfig");
        let _git_global =
            crate::store::tests::EnvGuard::set("GIT_CONFIG_GLOBAL", &global_gitconfig);
        let _git_nosys = crate::store::tests::EnvGuard::set("GIT_CONFIG_NOSYSTEM", "1");

        let origin = "https://git.acme.test";
        configure_git(origin).unwrap();

        let managed = store::origin_gitconfig_path(origin).unwrap();
        assert!(managed.starts_with(dir.join("git")));
        assert!(managed.is_file());
        let contents = std::fs::read_to_string(&managed).unwrap();
        assert_eq!(
            contents,
            "# Managed by gfct for https://git.acme.test\n[pull]\n\trebase = true\n[rebase]\n\tautoStash = true\n[alias]\n\tsync = !gfct sync\n"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let cfg_dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            let git_dir_mode = std::fs::metadata(dir.join("git"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = std::fs::metadata(&managed).unwrap().permissions().mode() & 0o777;
            assert_eq!(cfg_dir_mode, 0o700);
            assert_eq!(git_dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let include_key = include_if_key(origin);
        assert_eq!(
            include_key,
            "includeIf.hasconfig:remote.*.url:https://git.acme.test/**.path"
        );
        let entries = Command::new("git")
            .args(["config", "--global", "--get-all", &include_key])
            .output()
            .unwrap();
        assert!(entries.status.success());
        let lines: Vec<_> = String::from_utf8(entries.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(lines, vec![git_config_path(&managed).unwrap()]);

        let cred_entries = Command::new("git")
            .args([
                "config",
                "--global",
                "--get-all",
                "credential.https://git.acme.test.helper",
            ])
            .output()
            .unwrap();
        assert!(cred_entries.status.success());
        let cred_lines: Vec<_> = String::from_utf8(cred_entries.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(cred_lines.len(), 2);
        assert_eq!(cred_lines[0], "");
        assert!(cred_lines[1].ends_with(" auth git-credential"));

        // Matching origin repository inherits pull.rebase = true and rebase.autoStash = true.
        let matching_repo = root.join("repo-acme");
        init_repo_with_origin(&matching_repo, "https://git.acme.test/acme/brain.git");
        assert_eq!(
            git_config_get(&matching_repo, "pull.rebase").as_deref(),
            Some("true")
        );
        assert_eq!(
            git_config_get(&matching_repo, "rebase.autoStash").as_deref(),
            Some("true")
        );

        assert_eq!(
            git_config_get(&matching_repo, "alias.sync").as_deref(),
            Some("!gfct sync")
        );

        // Other origins (GitHub and prefix-spoofed domains) are untouched.
        let github_repo = root.join("repo-github");
        init_repo_with_origin(&github_repo, "https://github.com/acme/brain.git");
        assert_eq!(git_config_get(&github_repo, "pull.rebase"), None);
        assert_eq!(git_config_get(&github_repo, "rebase.autoStash"), None);
        assert_eq!(git_config_get(&github_repo, "alias.sync"), None);

        let evil_repo = root.join("repo-evil");
        init_repo_with_origin(&evil_repo, "https://git.acme.test.evil.test/acme/brain.git");
        assert_eq!(git_config_get(&evil_repo, "pull.rebase"), None);
        assert_eq!(git_config_get(&evil_repo, "rebase.autoStash"), None);
        assert_eq!(git_config_get(&evil_repo, "alias.sync"), None);

        // Re-running configure_git is idempotent (exactly one includeIf entry, no temp leftovers).
        configure_git(origin).unwrap();
        let entries_after = Command::new("git")
            .args(["config", "--global", "--get-all", &include_key])
            .output()
            .unwrap();
        assert!(entries_after.status.success());
        let lines_after: Vec<_> = String::from_utf8(entries_after.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(lines_after.len(), 1);
        assert_eq!(lines_after[0], git_config_path(&managed).unwrap());

        let leftovers: Vec<_> = std::fs::read_dir(dir.join("git"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        let _ = std::fs::remove_dir_all(&root);
    }
}
