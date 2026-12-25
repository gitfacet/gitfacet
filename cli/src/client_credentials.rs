//! Client-credentials sign-in for service accounts (OAuth 2.0 client credentials grant).
//!
//! `gfct auth login --url <gateway>` takes this path when it has both a client ID and a secret:
//! `--client-id`, else `GITFACET_CLIENT_ID`; `--client-secret`, else `GITFACET_CLIENT_SECRET`.
//! With neither it signs in through the browser; with only one it fails.
//!
//! The gateway's discovery document names the token endpoint (`gitfacet_token_endpoint`). The
//! secret is exchanged there for a machine token valid at most an hour, which git sends as the HTTP
//! Basic password. The credential helper exchanges again when the token has under two minutes left.
//!
//! A secret read from `GITFACET_CLIENT_SECRET` is never written anywhere: renewal reads the variable
//! again. A secret passed with `--client-secret` is kept in `hosts.json` (0600), or renewal would
//! fail after an hour; the CLI warns that the command line can leak through shell history and
//! process lists.

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::Deserialize;

use crate::login::{
    check_https, configure_git, http, now, print_git_configured, sanitize, LoginArgs,
};
use crate::store::{self, Host, HostEntry, Store};

pub const CLIENT_ID_VAR: &str = "GITFACET_CLIENT_ID";
pub const CLIENT_SECRET_VAR: &str = "GITFACET_CLIENT_SECRET";

/// Where a value came from, for messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Flag,
    Env,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Credentials {
    pub client_id: String,
    pub client_id_source: Source,
    pub secret: String,
    pub secret_source: Source,
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Client ID and secret from the flags, else the environment. `None` when neither is given.
pub fn resolve(
    flag_id: Option<&str>,
    flag_secret: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<Credentials>> {
    let id = flag_id
        .map(|v| (v.trim().to_string(), Source::Flag))
        .or_else(|| env(CLIENT_ID_VAR).map(|v| (v, Source::Env)));
    let secret = flag_secret
        .map(|v| (v.trim().to_string(), Source::Flag))
        .or_else(|| env(CLIENT_SECRET_VAR).map(|v| (v, Source::Env)));
    match (id, secret) {
        (None, None) => Ok(None),
        (Some(_), None) => {
            bail!(
                "a client ID is set but no secret: pass --client-secret or set {CLIENT_SECRET_VAR}"
            )
        }
        (None, Some(_)) => {
            bail!(
                "a client secret is set but no client ID: pass --client-id or set {CLIENT_ID_VAR}"
            )
        }
        (Some((client_id, client_id_source)), Some((secret, secret_source))) => {
            if client_id.is_empty() || secret.is_empty() {
                bail!("the client ID and secret must not be empty");
            }
            if client_id.contains(['\n', '\r', '\0', ':']) || secret.contains(['\n', '\r', '\0']) {
                bail!("the client ID or secret contains a forbidden character");
            }
            Ok(Some(Credentials {
                client_id,
                client_id_source,
                secret,
                secret_source,
            }))
        }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<i64>,
}

#[derive(Deserialize)]
struct OAuthError {
    error: String,
}

/// Exchanges the client ID and secret for a machine token. Returns the token and its expiry
/// (seconds since the epoch).
pub fn exchange(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    client_id: &str,
    secret: &str,
) -> Result<(String, i64)> {
    check_https(endpoint, "token endpoint")?;
    // RFC 6749 §2.3.1: form-urlencode each value, then base64 "id:secret".
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let basic = STANDARD.encode(format!("{}:{}", enc(client_id), enc(secret)));
    let resp = client
        .post(endpoint)
        .header("Authorization", format!("Basic {basic}"))
        .form(&[("grant_type", "client_credentials")])
        .send()
        .with_context(|| format!("token endpoint unreachable: {}", sanitize(endpoint)))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        let code = serde_json::from_str::<OAuthError>(&body)
            .map(|e| e.error)
            .unwrap_or_default();
        return Err(match code.as_str() {
            "invalid_client" => anyhow!(
                "the client ID or secret was refused (revoked, mistyped, or its service account was removed)"
            ),
            "slow_down" => anyhow!("too many attempts; retry in a minute"),
            "" => anyhow!("token endpoint error: HTTP {status}"),
            other => anyhow!("token endpoint error: {}", sanitize(other)),
        });
    }
    let t: TokenResponse =
        serde_json::from_str(&body).context("unreadable token endpoint response")?;
    if t.access_token.is_empty() || t.access_token.contains(['\n', '\r', '\0']) {
        bail!("token endpoint returned an invalid token");
    }
    let exp = crate::login::decode_claims(&t.access_token)
        .ok()
        .and_then(|c| c.exp)
        .unwrap_or_else(|| now() + t.expires_in.unwrap_or(0));
    Ok((t.access_token, exp))
}

/// `gfct auth login` with client credentials.
pub fn login(
    args: &LoginArgs,
    origin: &str,
    creds: Credentials,
    token_endpoint: Option<String>,
) -> Result<()> {
    let endpoint = token_endpoint.with_context(|| {
        format!(
            "{} does not offer client credentials (no gitfacet_token_endpoint in its discovery document)",
            sanitize(origin)
        )
    })?;
    check_https(&endpoint, "gitfacet_token_endpoint")?;
    let source = match creds.client_id_source {
        Source::Flag => "--client-id",
        Source::Env => CLIENT_ID_VAR,
    };
    eprintln!(
        "gfct: signing in to {} as client {} (from {source}); the secret goes to {}",
        sanitize(origin),
        sanitize(&creds.client_id),
        sanitize(&endpoint)
    );
    if creds.secret_source == Source::Flag {
        eprintln!(
            "gfct: warning: a secret on the command line can end up in shell history and process lists; \
             prefer {CLIENT_SECRET_VAR}. It is kept in hosts.json so tokens can be renewed; \
             `gfct auth logout` removes it."
        );
    }
    let client = http()?;
    let (token, _exp) = exchange(&client, &endpoint, &creds.client_id, &creds.secret)?;
    let name = match args.profile.as_deref() {
        Some(p) => {
            if !store::valid_profile_name(p) {
                bail!("invalid profile name: must be 1..=64 characters with no whitespace or control characters")
            }
            p.to_string()
        }
        None => store::default_profile_name(Some(&creds.client_id)),
    };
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
                issuer: String::new(),
                client_id: creds.client_id.clone(),
                // Only a secret given on the command line is stored; one from the environment never is.
                client_secret: (creds.secret_source == Source::Flag).then(|| creds.secret.clone()),
                token_endpoint: endpoint,
                id_token: Some(token),
                refresh_token: None,
                email: None,
                client_credentials: true,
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
        "✓ Logged in to {} as client {} (profile {})",
        sanitize(origin),
        sanitize(&creds.client_id),
        sanitize(&name)
    );
    if !args.skip_git_config {
        print_git_configured(origin);
    }
    Ok(())
}

/// Credential helper: a new token for a client-credentials profile. Uses `GITFACET_CLIENT_SECRET`
/// when set (and `GITFACET_CLIENT_ID`, if set, names this client), else the stored secret.
pub fn renew(host: &Host) -> Result<String> {
    let secret = secret_for(host, env_value)?;
    let (token, _exp) = exchange(&http()?, &host.token_endpoint, &host.client_id, &secret)?;
    Ok(token)
}

fn secret_for(host: &Host, env: impl Fn(&str) -> Option<String>) -> Result<String> {
    let env_matches = env(CLIENT_ID_VAR).is_none_or(|id| id == host.client_id);
    if env_matches {
        if let Some(s) = env(CLIENT_SECRET_VAR) {
            return Ok(s);
        }
    }
    host.client_secret.clone().with_context(|| {
        format!(
            "{CLIENT_SECRET_VAR} is needed to renew the token of client {}",
            sanitize(&host.client_id)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn both_values_select_client_credentials_and_flags_win() {
        let c = resolve(
            None,
            None,
            env(&[(CLIENT_ID_VAR, "gfc_1"), (CLIENT_SECRET_VAR, "s1")]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (c.client_id.as_str(), c.client_id_source),
            ("gfc_1", Source::Env)
        );
        assert_eq!((c.secret.as_str(), c.secret_source), ("s1", Source::Env));
        let c = resolve(
            Some("gfc_2"),
            Some("s2"),
            env(&[(CLIENT_ID_VAR, "gfc_1"), (CLIENT_SECRET_VAR, "s1")]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (c.client_id.as_str(), c.client_id_source),
            ("gfc_2", Source::Flag)
        );
        assert_eq!((c.secret.as_str(), c.secret_source), ("s2", Source::Flag));
        // Mixed sources are fine.
        let c = resolve(Some("gfc_2"), None, env(&[(CLIENT_SECRET_VAR, "s1")]))
            .unwrap()
            .unwrap();
        assert_eq!(
            (c.client_id_source, c.secret_source),
            (Source::Flag, Source::Env)
        );
    }

    #[test]
    fn neither_means_interactive_and_one_alone_fails() {
        assert_eq!(resolve(None, None, env(&[])).unwrap(), None);
        let e = resolve(None, None, env(&[(CLIENT_ID_VAR, "gfc_1")])).unwrap_err();
        assert!(format!("{e}").contains(CLIENT_SECRET_VAR), "{e}");
        let e = resolve(None, Some("s"), env(&[])).unwrap_err();
        assert!(format!("{e}").contains("--client-id"), "{e}");
        assert!(resolve(Some("gfc:1"), Some("s"), env(&[])).is_err());
    }

    fn host(secret: Option<&str>) -> Host {
        Host {
            issuer: String::new(),
            client_id: "gfc_1".into(),
            client_secret: secret.map(str::to_string),
            token_endpoint: "https://app.acme.test/api/oauth/token".into(),
            id_token: None,
            refresh_token: None,
            email: None,
            client_credentials: true,
            ..Host::default()
        }
    }

    #[test]
    fn renewal_prefers_the_environment_then_the_stored_secret() {
        assert_eq!(
            secret_for(&host(Some("stored")), env(&[(CLIENT_SECRET_VAR, "env")])).unwrap(),
            "env"
        );
        assert_eq!(
            secret_for(&host(Some("stored")), env(&[])).unwrap(),
            "stored"
        );
        // A variable naming another client is not used for this one.
        assert_eq!(
            secret_for(
                &host(Some("stored")),
                env(&[(CLIENT_ID_VAR, "gfc_2"), (CLIENT_SECRET_VAR, "env")])
            )
            .unwrap(),
            "stored"
        );
        let e = secret_for(&host(None), env(&[])).unwrap_err();
        assert!(format!("{e}").contains(CLIENT_SECRET_VAR), "{e}");
    }
}
