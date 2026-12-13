//! `gfct auth whoami` and `gfct auth logout`.

use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::login::{decode_claims, now, sanitize};
use crate::store::{self, Host, Store};

#[derive(clap::Args)]
pub struct WhoamiArgs {
    /// Show one gateway. Without this option, show every stored gateway.
    #[arg(long)]
    pub url: Option<String>,
    /// Emit machine-readable JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(clap::Args)]
pub struct LogoutArgs {
    /// Gateway to sign out from.
    #[arg(long, conflicts_with = "all", required_unless_present = "all")]
    pub url: Option<String>,
    /// Sign out from every stored gateway.
    #[arg(long, conflicts_with = "url")]
    pub all: bool,
    /// Leave global git configuration unchanged.
    #[arg(long)]
    pub skip_git_config: bool,
}

#[derive(Debug, Serialize)]
struct HostSummary {
    gateway: String,
    email: String,
    identity: String,
    issuer: String,
    client_id: String,
    token_status: String,
    expires_at: Option<String>,
    relative: String,
    refresh_token: String,
}

#[derive(Debug, Serialize)]
struct WhoamiOutput {
    hosts: Vec<HostSummary>,
}

fn civil_date(seconds: i64) -> (i64, u32, u32) {
    // Howard Hinnant's proleptic Gregorian conversion, with days relative to 1970-01-01.
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 }.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096).div_euclid(365);
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2).div_euclid(153);
    let d = doy - (153 * mp + 2).div_euclid(5) + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m as u32, d as u32)
}

fn rfc3339(seconds: i64) -> String {
    let (year, month, day) = civil_date(seconds);
    let sod = seconds.rem_euclid(86_400);
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn relative(exp: i64, current: i64) -> String {
    let delta = exp - current;
    if delta >= 0 {
        format!("in {delta}s")
    } else {
        format!("{}s ago", delta.saturating_abs())
    }
}

fn summary(gateway: &str, host: &Host, current: i64) -> HostSummary {
    let claims = host
        .id_token
        .as_deref()
        .and_then(|token| decode_claims(token).ok());
    let exp = claims.as_ref().and_then(|c| c.exp);
    let email = host
        .email
        .as_deref()
        .or_else(|| claims.as_ref().and_then(|c| c.email.as_deref()))
        .map(sanitize)
        .unwrap_or_else(|| "<unknown>".to_string());
    let (token_status, expires_at, relative_time) = match (host.id_token.as_ref(), exp) {
        (None, _) => ("missing".to_string(), None, "unknown".to_string()),
        (Some(_), Some(exp)) if exp <= current => (
            "expired".to_string(),
            Some(rfc3339(exp)),
            relative(exp, current),
        ),
        (Some(_), Some(exp)) if exp <= current + 120 => (
            "expiring soon".to_string(),
            Some(rfc3339(exp)),
            relative(exp, current),
        ),
        (Some(_), Some(exp)) => (
            "valid".to_string(),
            Some(rfc3339(exp)),
            relative(exp, current),
        ),
        (Some(_), None) => ("expired".to_string(), None, "unknown".to_string()),
    };
    HostSummary {
        gateway: sanitize(gateway),
        email: email.clone(),
        identity: email,
        issuer: sanitize(&host.issuer),
        client_id: sanitize(&host.client_id),
        token_status,
        expires_at,
        relative: relative_time,
        refresh_token: if host.refresh_token.is_some() {
            "yes"
        } else {
            "no"
        }
        .to_string(),
    }
}

pub fn whoami(args: WhoamiArgs) -> Result<()> {
    let selected = args.url.as_deref().map(store::origin).transpose()?;
    let _lock = Store::lock()?;
    let st = Store::load()?;
    if let Some(origin) = selected.as_deref() {
        if !st.hosts.contains_key(origin) {
            bail!("not logged in to {}", sanitize(origin));
        }
    }
    let current = now();
    let hosts = st
        .hosts
        .iter()
        .filter(|(origin, _)| {
            selected
                .as_deref()
                .is_none_or(|want| want == origin.as_str())
        })
        .map(|(origin, host)| summary(origin, host, current))
        .collect::<Vec<_>>();
    let output = WhoamiOutput { hosts };
    if args.json {
        println!("{}", serde_json::to_string(&output)?);
        return Ok(());
    }
    if output.hosts.is_empty() {
        if selected.is_some() {
            bail!("not logged in to the requested gateway");
        }
        println!("No logged-in gateways.");
        return Ok(());
    }
    for host in output.hosts {
        println!("gateway: {}", host.gateway);
        println!("  identity: {}", host.identity);
        println!("  issuer: {}", host.issuer);
        println!("  client_id: {}", host.client_id);
        println!("  token: {}", host.token_status);
        println!(
            "  expires: {}",
            host.expires_at.as_deref().unwrap_or("<unknown>")
        );
        println!("  time: {}", host.relative);
        println!("  refresh token: {}", host.refresh_token);
    }
    Ok(())
}

fn unset_git_helper(origin: &str) -> Result<()> {
    let key = format!("credential.{origin}.helper");
    let status = Command::new("git")
        .args(["config", "--global", "--unset-all", &key])
        .status()
        .context("git not found")?;
    if status.success() || status.code() == Some(5) {
        return Ok(());
    }
    bail!("git config --global --unset-all {} failed", sanitize(&key));
}

pub fn logout(args: LogoutArgs) -> Result<()> {
    let selected = args.url.as_deref().map(store::origin).transpose()?;
    let _lock = Store::lock()?;
    let mut st = Store::load()?;
    let (removed_count, dirty, unset) = if args.all {
        let origins = st.hosts.keys().cloned().collect::<Vec<_>>();
        let count = origins.len();
        st.hosts.clear();
        (count, count > 0, origins)
    } else {
        let origin = selected
            .as_deref()
            .context("either --url or --all is required")?;
        let existed = st.hosts.remove(origin).is_some();
        (usize::from(existed), existed, vec![origin.to_string()])
    };
    if !args.skip_git_config {
        for origin in &unset {
            unset_git_helper(origin)?;
        }
    }
    if dirty {
        st.save()?;
    }
    if args.all {
        eprintln!("Logged out from {removed_count} gateway(s).");
    } else if let Some(origin) = selected {
        eprintln!("Logged out from {}.", sanitize(&origin));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    #[test]
    fn epoch_and_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(rfc3339(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn status_and_json_never_include_token_material() {
        let current = now();
        let payload = URL_SAFE_NO_PAD.encode(format!(
            r#"{{"iss":"https://idp.example","email":"alice@example","aud":"cli","exp":{}}}"#,
            current + 60
        ));
        let id = format!("h.{payload}.s");
        let host = Host {
            issuer: "https://idp.example".into(),
            client_id: "cli".into(),
            client_secret: Some("client-secret".into()),
            token_endpoint: "https://idp.example/token".into(),
            id_token: Some(id.clone()),
            refresh_token: Some("refresh-secret".into()),
            email: None,
        };
        let out = serde_json::to_string(&summary("https://git.example", &host, current)).unwrap();
        assert!(out.contains("expiring soon"));
        assert!(!out.contains(&id));
        assert!(!out.contains("refresh-secret"));
        assert!(!out.contains("client-secret"));
    }
}
