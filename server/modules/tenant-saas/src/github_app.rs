//! GitHub credentials stay in the private SaaS gateway. Neither SDK errors nor
//! response bodies are propagated: both may contain credentials.
use super::{parse_rfc3339, read_bounded, unix_now, valid_token, DEFAULT_TOKEN_TTL, TOKEN_MARGIN};
use anyhow::{anyhow, bail, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use gitacl_core::Secret;
use ring::{
    rand::SystemRandom,
    signature::{RsaKeyPair, RSA_PKCS1_SHA256},
};
use serde::Deserialize;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct App {
    id: String,
    key: RsaKeyPair,
}

impl App {
    fn new(id: String, raw: String) -> Result<Self> {
        if id.parse::<u64>().ok().is_none_or(|n| n == 0) || !id.bytes().all(|b| b.is_ascii_digit())
        {
            bail!("invalid GitHub App ID");
        }
        let invalid = || anyhow!("invalid GitHub App private key");
        let text = if raw.contains("-----BEGIN") {
            raw
        } else {
            String::from_utf8(STANDARD.decode(raw).map_err(|_| invalid())?)
                .map_err(|_| invalid())?
        };
        let pem = pem::parse(text.replace("\\n", "\n")).map_err(|_| invalid())?;
        let key = match pem.tag() {
            "RSA PRIVATE KEY" => RsaKeyPair::from_der(pem.contents()),
            "PRIVATE KEY" => RsaKeyPair::from_pkcs8(pem.contents()),
            _ => return Err(invalid()),
        }
        .map_err(|_| invalid())?;
        Ok(Self { id, key })
    }

    fn jwt(&self, now: i64) -> Result<Secret, MintError> {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = serde_json::json!({"iss": self.id, "iat": now - 60, "exp": now + 540});
        let input = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                input.as_bytes(),
                &mut signature,
            )
            .map_err(|_| MintError::Unavailable)?;
        Ok(Secret::new(format!(
            "{input}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        )))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Provider {
    ByoGithub,
    ManagedGithub,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Scope {
    pub provider: Provider,
    pub installation_id: u64,
    pub github_repo_id: u64,
}

impl Scope {
    pub fn valid(self) -> bool {
        // IDs are serialized by JavaScript as exact positive integers.
        [self.installation_id, self.github_repo_id]
            .into_iter()
            .all(|n| (1..=9_007_199_254_740_991).contains(&n))
    }
}

pub struct GitHubAppMinter {
    primary: App,
    storage: Option<App>,
    require_local: bool,
    api: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for GitHubAppMinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubAppMinter")
            .field("storage_configured", &self.storage.is_some())
            .field("require_local", &self.require_local)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(super) enum MintError {
    Denied,
    Unavailable,
}

#[derive(Deserialize)]
struct GitHubResponse {
    token: String,
    expires_at: String,
}

impl GitHubAppMinter {
    /// Missing primary key keeps the legacy route available during provisioning.
    /// An invalid key or strict mode must never silently downgrade to web minting.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>> {
        let var = |name| {
            get(name)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        let require_local = match var("REQUIRE_LOCAL_GITHUB_TOKEN").as_deref() {
            Some("1") => true,
            Some("0") | None => false,
            _ => bail!("REQUIRE_LOCAL_GITHUB_TOKEN must be 0 or 1"),
        };
        let Some(key) = var("GITHUB_APP_PRIVATE_KEY") else {
            if require_local {
                bail!("GITHUB_APP_PRIVATE_KEY is required for local minting");
            }
            return Ok(None);
        };
        let primary = App::new(
            var("GITHUB_APP_ID").ok_or_else(|| anyhow!("GITHUB_APP_ID is required"))?,
            key,
        )?;
        let storage = match (
            var("GITHUB_STORAGE_APP_ID"),
            var("GITHUB_STORAGE_APP_PRIVATE_KEY"),
        ) {
            (Some(id), Some(key)) => Some(App::new(id, key)?),
            (None, None) => None,
            _ => bail!("both GitHub storage App credentials are required when configured"),
        };
        let api = var("GITHUB_API_URL").unwrap_or_else(|| "https://api.github.com".into());
        let url = reqwest::Url::parse(&api).map_err(|_| anyhow!("invalid GITHUB_API_URL"))?;
        let loopback_test = cfg!(test)
            && url.scheme() == "http"
            && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        if (url.scheme() != "https" && !loopback_test)
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            bail!("GITHUB_API_URL requires HTTPS without credentials, query or fragment");
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("gitfacet-gateway")
            .build()
            .map_err(|_| anyhow!("cannot initialize GitHub client"))?;
        Ok(Some(Self {
            primary,
            storage,
            require_local,
            api: url.as_str().trim_end_matches('/').into(),
            http,
        }))
    }

    pub(super) fn needs_web_fallback(&self, provider: Provider) -> bool {
        provider == Provider::ManagedGithub && self.storage.is_none() && !self.require_local
    }

    pub(super) async fn mint(
        &self,
        scope: Scope,
        ttl: Duration,
    ) -> Result<(Secret, Instant), MintError> {
        use MintError::Unavailable;
        if !scope.valid() {
            return Err(Unavailable);
        }
        let app = match scope.provider {
            Provider::ByoGithub => &self.primary,
            Provider::ManagedGithub => self.storage.as_ref().ok_or(Unavailable)?,
        };
        let jwt = app.jwt(unix_now())?;
        let response = self
            .http
            .post(format!(
                "{}/app/installations/{}/access_tokens",
                self.api, scope.installation_id
            ))
            .bearer_auth(jwt.expose())
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .json(&serde_json::json!({
                "repository_ids": [scope.github_repo_id],
                "permissions": {"contents": "write", "metadata": "read"}
            }))
            .send()
            .await
            .map_err(|_| Unavailable)?;
        match response.status().as_u16() {
            200 | 201 => {}
            403 | 404 | 422 => return Err(MintError::Denied),
            _ => return Err(Unavailable),
        }
        let bytes = read_bounded(response).await.map_err(|_| Unavailable)?;
        let reply: GitHubResponse = serde_json::from_slice(&bytes).map_err(|_| Unavailable)?;
        if !valid_token(&reply.token)
            || !matches!(reply.expires_at.as_bytes().get(10), Some(b'T' | b't'))
        {
            return Err(Unavailable);
        }
        let exp = parse_rfc3339(&reply.expires_at).ok_or(Unavailable)?;
        let at = Instant::now();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Unavailable)?;
        let life = token_life(exp, now, ttl).ok_or(Unavailable)?;
        Ok((Secret::new(reply.token), at + life))
    }
}

fn token_life(exp: i64, now: Duration, ttl: Duration) -> Option<Duration> {
    let remaining = Duration::from_secs(exp.try_into().ok()?)
        .checked_sub(now)?
        .checked_sub(TOKEN_MARGIN)?;
    let life = remaining.min(ttl).min(DEFAULT_TOKEN_TTL);
    (!life.is_zero()).then_some(life)
}

#[test]
fn expiry_is_strict_and_clamped_even_for_unbounded_ttl() {
    let now = Duration::new(1_000_000, 567_000_000);
    for delta in -1..=4_000 {
        let exp = now.as_secs() as i64 + delta;
        for ttl in [Duration::ZERO, Duration::from_secs(60), Duration::MAX] {
            let life = token_life(exp, now, ttl);
            assert_eq!(life.is_some(), delta > 300 && !ttl.is_zero());
            if let Some(life) = life {
                assert!(life <= ttl && life <= Duration::from_secs(2700));
                assert!(now + life + Duration::from_secs(300) <= Duration::from_secs(exp as u64));
            }
        }
    }
    assert_eq!(token_life(300, Duration::ZERO, Duration::MAX), None);
    assert_eq!(token_life(i64::MIN, now, Duration::MAX), None);
}
