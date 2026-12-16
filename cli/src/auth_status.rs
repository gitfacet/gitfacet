//! `gfct auth whoami`, `switch`, and `logout`.
use crate::login::{decode_claims, now, sanitize};
use crate::store::{self, Host, Store};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::io::{self, IsTerminal, Write};
use std::process::Command;

#[derive(clap::Args)]
pub struct WhoamiArgs {
    #[arg(long)]
    pub url: Option<String>,
    #[arg(long, visible_alias = "user")]
    pub profile: Option<String>,
    #[arg(long)]
    pub json: bool,
}
#[derive(clap::Args)]
pub struct SwitchArgs {
    #[arg(long)]
    pub url: Option<String>,
    #[arg(long, visible_alias = "user")]
    pub profile: Option<String>,
}
#[derive(clap::Args)]
pub struct LogoutArgs {
    #[arg(long)]
    pub url: Option<String>,
    #[arg(long, conflicts_with = "all")]
    pub profile: Option<String>,
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub skip_git_config: bool,
}

#[derive(Debug, Serialize)]
struct HostSummary {
    gateway: String,
    profile: String,
    active: bool,
    /// `browser` (OIDC sign-in) or `client_credentials` (service account).
    mode: String,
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
    let days = seconds.div_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 }.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096).div_euclid(365);
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2).div_euclid(153);
    let d = doy - (153 * mp + 2).div_euclid(5) + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}
fn rfc3339(seconds: i64) -> String {
    let (y, m, d) = civil_date(seconds);
    let s = seconds.rem_euclid(86400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        (s % 3600) / 60,
        s % 60
    )
}
fn relative(exp: i64, current: i64) -> String {
    let d = exp - current;
    if d >= 0 {
        format!("in {d}s")
    } else {
        format!("{}s ago", d.saturating_abs())
    }
}
fn summary(gateway: &str, profile: &str, active: bool, host: &Host, current: i64) -> HostSummary {
    let claims = host.id_token.as_deref().and_then(|t| decode_claims(t).ok());
    let exp = claims.as_ref().and_then(|c| c.exp);
    let email = host
        .email
        .as_deref()
        .or_else(|| claims.as_ref().and_then(|c| c.email.as_deref()))
        .map(sanitize)
        .unwrap_or_else(|| "<unknown>".into());
    let (status, at, rel) = match (host.id_token.as_ref(), exp) {
        (None, _) => (("missing".into()), None, "unknown".into()),
        (Some(_), Some(e)) if e <= current => {
            (("expired".into()), Some(rfc3339(e)), relative(e, current))
        }
        (Some(_), Some(e)) if e <= current + 120 => (
            ("expiring soon".into()),
            Some(rfc3339(e)),
            relative(e, current),
        ),
        (Some(_), Some(e)) => (("valid".into()), Some(rfc3339(e)), relative(e, current)),
        (Some(_), None) => ("expired".into(), None, "unknown".into()),
    };
    let identity = if host.client_credentials {
        format!("client {}", sanitize(&host.client_id))
    } else {
        email.clone()
    };
    HostSummary {
        gateway: sanitize(gateway),
        profile: sanitize(profile),
        active,
        mode: if host.client_credentials {
            "client_credentials"
        } else {
            "browser"
        }
        .into(),
        email,
        identity,
        issuer: sanitize(&host.issuer),
        client_id: sanitize(&host.client_id),
        token_status: status,
        expires_at: at,
        relative: rel,
        refresh_token: if host.refresh_token.is_some() {
            "yes"
        } else {
            "no"
        }
        .into(),
    }
}
fn resolve_single_origin(st: &Store, url: Option<&str>) -> Result<String> {
    if let Some(u) = url {
        return store::origin(u);
    }
    match st.hosts.len() {
        1 => Ok(st.hosts.keys().next().unwrap().clone()),
        0 => bail!("no logged-in gateways; specify --url <gateway>"),
        _ => bail!(
            "multiple gateways are configured: {}; specify --url <gateway>",
            st.hosts.keys().cloned().collect::<Vec<_>>().join(", ")
        ),
    }
}

pub fn whoami(args: WhoamiArgs) -> Result<()> {
    if let Some(p) = args.profile.as_deref() {
        if !store::valid_profile_name(p) {
            bail!("invalid profile name")
        }
    }
    let selected = args.url.as_deref().map(store::origin).transpose()?;
    let _lock = Store::lock()?;
    let st = Store::load()?;
    if let Some(o) = selected.as_deref() {
        if !st.hosts.contains_key(o) {
            bail!("not logged in to {}", sanitize(o));
        }
    }
    let mut hosts = Vec::new();
    for (o, e) in &st.hosts {
        if selected.as_deref().is_some_and(|w| w != o) {
            continue;
        }
        for (p, h) in &e.profiles {
            if args.profile.as_deref().is_some_and(|w| w != p) {
                continue;
            }
            hosts.push(summary(o, p, e.active.as_deref() == Some(p), h, now()));
        }
    }
    if hosts.is_empty() && (selected.is_some() || args.profile.is_some()) {
        bail!("not logged in to the requested gateway/profile");
    }
    if args.json {
        println!("{}", serde_json::to_string(&WhoamiOutput { hosts })?);
        return Ok(());
    }
    if hosts.is_empty() {
        println!("No logged-in gateways.");
        return Ok(());
    }
    for h in hosts {
        println!("gateway: {}", h.gateway);
        println!(
            "  profile: {}{}",
            h.profile,
            if h.active { " (active)" } else { "" }
        );
        println!("  mode: {}", h.mode);
        println!("  identity: {}", h.identity);
        println!("  email: {}", h.email);
        println!("  issuer: {}", h.issuer);
        println!("  client_id: {}", h.client_id);
        println!("  token: {}", h.token_status);
        println!(
            "  expires: {}",
            h.expires_at.as_deref().unwrap_or("<unknown>")
        );
        println!("  time: {}", h.relative);
        println!("  refresh token: {}", h.refresh_token);
    }
    Ok(())
}

pub fn switch(args: SwitchArgs) -> Result<()> {
    if let Some(p) = args.profile.as_deref() {
        if !store::valid_profile_name(p) {
            bail!("invalid profile name")
        }
    }
    enum SwitchPlan {
        Apply {
            origin: String,
            target: String,
        },
        Prompt {
            origin: String,
            active: Option<String>,
            names: Vec<String>,
        },
    }
    let plan = {
        let _lock = Store::lock()?;
        let st = Store::load()?;
        let o = resolve_single_origin(&st, args.url.as_deref())?;
        let e = st
            .hosts
            .get(&o)
            .context("not logged in to requested gateway")?;
        if e.profiles.is_empty() {
            bail!("no profiles are stored for {o}")
        }
        if let Some(w) = args.profile.as_deref() {
            let target = if e.profiles.contains_key(w) {
                w.to_string()
            } else {
                let m = e
                    .profiles
                    .iter()
                    .filter(|(_, h)| h.email.as_deref() == Some(w))
                    .map(|(n, _)| n.clone())
                    .collect::<Vec<_>>();
                if m.len() == 1 {
                    m[0].clone()
                } else {
                    bail!("profile {w} was not found for {o}")
                }
            };
            SwitchPlan::Apply { origin: o, target }
        } else if e.profiles.len() < 2 {
            bail!("there is no other profile to switch to for {o}")
        } else if e.profiles.len() == 2 {
            let target = e
                .profiles
                .keys()
                .find(|n| Some(n.as_str()) != e.active.as_deref())
                .cloned()
                .unwrap();
            SwitchPlan::Apply { origin: o, target }
        } else if !io::stdin().is_terminal() {
            bail!("multiple profiles are available for {o}; re-run with --profile <name>")
        } else {
            SwitchPlan::Prompt {
                origin: o,
                active: e.active.clone(),
                names: e.profiles.keys().cloned().collect(),
            }
        }
    };

    let (o, target) = match plan {
        SwitchPlan::Apply { origin, target } => (origin, target),
        SwitchPlan::Prompt {
            origin,
            active,
            names,
        } => {
            for (i, n) in names.iter().enumerate() {
                eprintln!(
                    "  {}. {}{}",
                    i + 1,
                    n,
                    if active.as_deref() == Some(n) {
                        " (active)"
                    } else {
                        ""
                    }
                );
            }
            eprint!("Select profile: ");
            let _ = io::stderr().flush();
            let mut s = String::new();
            io::stdin().read_line(&mut s)?;
            let i: usize = s.trim().parse().context("invalid profile selection")?;
            let target = names
                .get(i.checked_sub(1).context("invalid profile selection")?)
                .cloned()
                .context("invalid profile selection")?;
            (origin, target)
        }
    };

    {
        let _lock = Store::lock()?;
        let mut st = Store::load()?;
        let e = st
            .hosts
            .get_mut(&o)
            .context("not logged in to requested gateway")?;
        if !e.profiles.contains_key(&target) {
            bail!("profile {target} was not found for {o}")
        }
        e.active = Some(target.clone());
        st.save()?;
    }
    eprintln!(
        "Switched {} to profile {}.",
        sanitize(&o),
        sanitize(&target)
    );
    Ok(())
}

fn unset_git_helper(origin: &str) -> Result<()> {
    let key = format!("credential.{origin}.helper");
    let s = Command::new("git")
        .args(["config", "--global", "--unset-all", &key])
        .status()
        .context("git not found")?;
    if s.success() || s.code() == Some(5) {
        Ok(())
    } else {
        bail!("git config --global --unset-all {} failed", sanitize(&key))
    }
}
pub fn logout(args: LogoutArgs) -> Result<()> {
    if args.url.is_none() && args.profile.is_none() && !args.all {
        bail!("one of --url, --profile, or --all is required")
    }
    if let Some(p) = args.profile.as_deref() {
        if !store::valid_profile_name(p) {
            bail!("invalid profile name")
        }
    }
    let _lock = Store::lock()?;
    let mut st = Store::load()?;
    let mut dirty = false;
    let mut unset = Vec::new();
    let mut notices = Vec::new();
    // What was removed, for the confirmation: (origin, profiles), or why nothing was.
    let mut removed: Vec<(String, Vec<String>)> = Vec::new();
    let mut nothing = None;
    if args.all && args.url.is_none() {
        if st.hosts.is_empty() {
            nothing = Some("not logged in to any gateway".to_string());
        } else {
            dirty = true;
            unset.extend(st.hosts.keys().cloned());
            removed.extend(
                st.hosts
                    .iter()
                    .map(|(o, e)| (o.clone(), e.profiles.keys().cloned().collect())),
            );
            st.hosts.clear();
        }
    } else if args.all {
        let o = store::origin(args.url.as_deref().unwrap())?;
        if let Some(e) = st.hosts.remove(&o) {
            dirty = true;
            removed.push((o.clone(), e.profiles.keys().cloned().collect()));
        } else {
            nothing = Some(format!("not logged in to {o}"));
        }
        unset.push(o);
    } else {
        let o = if let Some(u) = args.url.as_deref() {
            store::origin(u)?
        } else {
            resolve_single_origin(&st, None)?
        };
        if let Some(e) = st.hosts.get_mut(&o) {
            if let Some(p) = args.profile.as_deref() {
                if e.profiles.remove(p).is_some() {
                    dirty = true;
                    removed.push((o.clone(), vec![p.to_string()]));
                } else {
                    nothing = Some(format!("no profile {p} for {o}"));
                }
            } else if let Some(target) = e
                .active
                .clone()
                .or_else(|| e.profiles.keys().next().cloned())
            {
                if e.profiles.remove(&target).is_some() {
                    dirty = true;
                    removed.push((o.clone(), vec![target]));
                }
            }
            if e.profiles.is_empty() {
                st.hosts.remove(&o);
                dirty = true;
                unset.push(o.clone())
            } else if e
                .active
                .as_deref()
                .is_none_or(|a| !e.profiles.contains_key(a))
            {
                let n = e.profiles.keys().next().cloned().unwrap();
                e.active = Some(n.clone());
                dirty = true;
                notices.push(format!("active profile for {o} is now {n}"));
            }
        } else {
            nothing = Some(format!("not logged in to {o}"));
            if args.profile.is_none() {
                unset.push(o)
            }
        }
    }
    if !args.skip_git_config {
        for o in &unset {
            unset_git_helper(o)?
        }
    }
    if dirty {
        st.save()?
    }
    for (o, profiles) in &removed {
        eprintln!("{}", logged_out_message(o, profiles));
    }
    if removed.is_empty() {
        if let Some(why) = nothing {
            eprintln!("gfct: {}; nothing to log out", sanitize(&why));
        }
    }
    for n in notices {
        eprintln!("gfct: {}", sanitize(&n))
    }
    Ok(())
}

/// Confirmation line of `gfct auth logout`.
fn logged_out_message(origin: &str, profiles: &[String]) -> String {
    let names = profiles
        .iter()
        .map(|p| sanitize(p))
        .collect::<Vec<_>>()
        .join(", ");
    match profiles.len() {
        0 => format!("✓ Logged out of {}", sanitize(origin)),
        1 => format!("✓ Logged out of {} (profile {names})", sanitize(origin)),
        _ => format!("✓ Logged out of {} (profiles {names})", sanitize(origin)),
    }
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
            client_credentials: false,
        };
        let out = serde_json::to_string(&summary(
            "https://git.example",
            "alice@example",
            true,
            &host,
            current,
        ))
        .unwrap();
        assert!(out.contains("expiring soon"));
        assert!(!out.contains(&id));
        assert!(!out.contains("refresh-secret"));
        assert!(!out.contains("client-secret"));
    }
}
