//! GitFacet Runner Protocol v1 client.
use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::Signer;
use reqwest::blocking::{RequestBuilder, Response};
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;
use zeroize::Zeroizing;

pub const REGISTER_PATH: &str = "/api/v1/runner/register";
pub const POLL_PATH: &str = "/api/v1/runner/poll";
pub const CLAIM_PATH: &str = "/api/v1/runner/claim";
const MAX_RESPONSE: u64 = 16 * 1024 * 1024;

#[derive(Serialize)]
pub struct RegisterRequest<'a> {
    pub registration_token: &'a str,
    pub name: &'a str,
    pub ephemeral: bool,
    pub signing_public_key_b64: String,
    pub encryption_public_key_b64: String,
    pub labels: &'a [String],
}

#[derive(Deserialize)]
pub struct Registration {
    pub runner_id: String,
    pub pool_id: String,
    pub workspace_id: String,
    pub poll_interval_ms: u64,
}

#[derive(Serialize)]
pub struct Capabilities {
    pub docker: bool,
    pub arch: &'static str,
    pub os: &'static str,
}

#[derive(Deserialize)]
pub struct Offer {
    pub job_id: String,
    pub lease_id: String,
}

#[derive(Deserialize)]
pub struct SealedSecret {
    #[allow(dead_code)] // Informative: the runner holds a single decryption key.
    pub key_id: String,
    pub ciphertext_b64: String,
}

/// No `Debug`: this holds bearer tokens.
#[derive(Deserialize)]
pub struct Claim {
    pub token: Zeroizing<String>,
    pub clone_url: String,
    pub head_sha: String,
    pub timeout_minutes: u32,
    pub image: Option<String>,
    pub env: BTreeMap<String, String>,
    pub commands_b64: String,
    pub allowlist_json: Vec<String>,
    pub sealed_secrets: BTreeMap<String, SealedSecret>,
    pub id_token: Zeroizing<String>,
    pub callback_token: Zeroizing<String>,
    pub callback_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Success,
    Failure,
    TimedOut,
    Cancelled,
}

#[derive(Debug)]
pub enum ApiError {
    /// Network failure, throttling or server error: worth retrying.
    Transient(String),
    /// The server understood and refused.
    Refused { status: u16, reason: String },
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(reason) => f.write_str(reason),
            Self::Refused { status, reason } => write!(f, "refused with HTTP {status}{reason}"),
        }
    }
}
impl std::error::Error for ApiError {}

/// `${METHOD}\n${PATH}\n${timestamp}\n${nonce}\n${lowercase_sha256_hex(raw_body)}`
pub fn signing_payload(
    method: &str,
    path: &str,
    timestamp: u64,
    nonce: &str,
    body: &[u8],
) -> String {
    let digest = hex(&Sha256::digest(body));
    format!("{method}\n{path}\n{timestamp}\n{nonce}\n{digest}")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("system randomness: {e}"))?;
    Ok(hex(&bytes))
}

pub struct Client {
    http: reqwest::blocking::Client,
    base: Url,
}

impl Client {
    pub fn new(base: Url) -> Result<Self> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(concat!("gfct-runner/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self { http, base })
    }

    fn post(&self, path: &str, body: Vec<u8>) -> RequestBuilder {
        let mut url = self.base.clone();
        url.set_path(path);
        self.http
            .post(url)
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(body)
    }

    pub fn register(&self, request: &RegisterRequest) -> Result<Registration> {
        let body = serde_json::to_vec(request)?;
        Ok(parse(send(self.post(REGISTER_PATH, body))?)?)
    }

    fn signed<T: Serialize>(
        &self,
        runner_id: &str,
        key: &ed25519_dalek::SigningKey,
        path: &str,
        body: &T,
    ) -> Result<Response, ApiError> {
        let internal = |e: String| ApiError::Transient(e);
        let body = serde_json::to_vec(body).map_err(|e| internal(e.to_string()))?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| internal(e.to_string()))?
            .as_secs();
        let nonce = random_hex::<16>().map_err(|e| internal(e.to_string()))?;
        let signature =
            key.sign(signing_payload("POST", path, timestamp, &nonce, &body).as_bytes());
        send(
            self.post(path, body)
                .header("X-GitFacet-Runner-Id", runner_id)
                .header("X-GitFacet-Timestamp", timestamp)
                .header("X-GitFacet-Nonce", nonce)
                .header(
                    "X-GitFacet-Signature",
                    format!("ed25519={}", STANDARD.encode(signature.to_bytes())),
                ),
        )
    }

    /// `None` when no job is waiting.
    pub fn poll(
        &self,
        runner_id: &str,
        key: &ed25519_dalek::SigningKey,
        capabilities: &Capabilities,
    ) -> Result<Option<Offer>, ApiError> {
        let body = serde_json::json!({ "capabilities": capabilities });
        let response = self.signed(runner_id, key, POLL_PATH, &body)?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        parse(response).map(Some)
    }

    pub fn claim(
        &self,
        runner_id: &str,
        key: &ed25519_dalek::SigningKey,
        offer: &Offer,
    ) -> Result<Claim, ApiError> {
        let body = serde_json::json!({ "job_id": offer.job_id, "lease_id": offer.lease_id });
        parse(self.signed(runner_id, key, CLAIM_PATH, &body)?)
    }

    pub fn callback(
        &self,
        url: &Url,
        token: &str,
        conclusion: Conclusion,
        logs: &str,
    ) -> Result<(), ApiError> {
        let body = serde_json::json!({ "conclusion": conclusion, "logs": logs });
        send(self.http.post(url.clone()).bearer_auth(token).json(&body)).map(drop)
    }
}

fn send(request: RequestBuilder) -> Result<Response, ApiError> {
    // `without_url` keeps error messages free of anything carried by a URL.
    let response = request
        .send()
        .map_err(|e| ApiError::Transient(format!("request failed: {}", root_cause(e))))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status.is_server_error()
        || status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::REQUEST_TIMEOUT
    {
        return Err(ApiError::Transient(format!("HTTP {}", status.as_u16())));
    }
    // Only a plain error code is worth showing: the rest of the body could echo the request.
    let reason = read(response)
        .ok()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body).ok())
        .and_then(|body| body["error"].as_str().map(str::to_owned))
        .filter(|code| {
            code.len() <= 64 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .map(|code| format!(" ({code})"))
        .unwrap_or_default();
    Err(ApiError::Refused {
        status: status.as_u16(),
        reason,
    })
}

fn root_cause(error: reqwest::Error) -> String {
    let error = anyhow::Error::from(error.without_url());
    format!("{error:#}")
}

fn read(response: Response) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let mut body = Zeroizing::new(Vec::new());
    response.take(MAX_RESPONSE).read_to_end(&mut body)?;
    Ok(body)
}

fn parse<T: DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    let body = read(response)
        .map_err(|e| ApiError::Transient(format!("cannot read the response: {e}")))?;
    // serde_json quotes unexpected values in its errors: report the position only.
    serde_json::from_slice(&body).map_err(|e| ApiError::Refused {
        status: 200,
        reason: format!(
            " and an unexpected body (line {}, column {})",
            e.line(),
            e.column()
        ),
    })
}
