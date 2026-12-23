//! Validation of everything the control plane sends, and in-memory secret decryption.
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::BTreeMap;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::protocol::{Claim, SealedSecret};

/// Name and value of a variable handed to the job. Values may be secret.
pub type EnvVar = (String, Zeroizing<Vec<u8>>);

const RESERVED_PREFIXES: &[&str] = &["GITFACET_", "GITHUB_", "LD_", "DYLD_", "BASH", "GIT_"];
const RESERVED_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    // Proxy controls.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "FTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    // Variables with a meaning to the shell itself.
    "PWD",
    "OLDPWD",
    "SHLVL",
    "SHELLOPTS",
    "IFS",
    "ENV",
    "PS4",
    "UID",
    "EUID",
    "PPID",
];

/// Accepts HTTPS, and plain HTTP only for loopback hosts or with the explicit local-test flag.
pub fn check_url(raw: &str, allow_insecure_http: bool) -> Result<Url> {
    let url = Url::parse(raw).context("invalid URL")?;
    let loopback = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => bail!("the URL has no host"),
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback || allow_insecure_http => {}
        "http" => {
            bail!("refusing a non-HTTPS URL (use --allow-insecure-http for local tests only)")
        }
        _ => bail!("the URL must use HTTPS"),
    }
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "the URL must not contain credentials"
    );
    Ok(url)
}

/// `^[A-Z][A-Z0-9_]{0,63}$`, minus the names that could change how the job or the runner behaves.
pub fn check_env_name(name: &str) -> Result<()> {
    let bytes = name.as_bytes();
    let well_formed = (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_uppercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_');
    ensure!(well_formed, "invalid variable name {name:?}");
    ensure!(
        !RESERVED_NAMES.contains(&name) && !RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)),
        "reserved variable name {name}"
    );
    Ok(())
}

pub fn check_image(image: &str) -> Result<()> {
    ensure!(
        !image.is_empty()
            && image.len() <= 512
            && !image.starts_with('-')
            && !image.chars().any(|c| c.is_whitespace() || c.is_control()),
        "invalid container image reference"
    );
    Ok(())
}

/// Decrypts NaCl sealed boxes in memory. Any sealed value outside the allowlist refuses the job.
pub fn unseal_secrets(
    key: &crypto_box::SecretKey,
    allowlist: &[String],
    sealed: &BTreeMap<String, SealedSecret>,
) -> Result<Vec<EnvVar>> {
    for name in allowlist {
        check_env_name(name)?;
    }
    let mut secrets = Vec::with_capacity(sealed.len());
    for (name, secret) in sealed {
        ensure!(
            allowlist.contains(name),
            "secret {name:?} is not in the job allowlist"
        );
        let ciphertext = STANDARD
            .decode(&secret.ciphertext_b64)
            .map_err(|_| anyhow!("secret {name} is not valid base64"))?;
        let value = key
            .unseal(&ciphertext)
            .map(Zeroizing::new)
            .map_err(|_| anyhow!("secret {name} is not encrypted for this runner's key"))?;
        ensure!(!value.contains(&0), "secret {name} contains a NUL byte");
        secrets.push((name.clone(), value));
    }
    Ok(secrets)
}

/// A claim whose every field has been checked.
pub struct JobSpec {
    pub clone_url: Url,
    pub timeout_minutes: u32,
    pub image: Option<String>,
    pub commands: Vec<u8>,
    /// Job variables, then secrets (which win on a name clash), then the identity token.
    pub env: Vec<EnvVar>,
}

pub fn validate(claim: &Claim, secrets: &[EnvVar], allow_insecure_http: bool) -> Result<JobSpec> {
    let clone_url = check_url(&claim.clone_url, allow_insecure_http).context("clone_url")?;
    ensure!(
        (1..=60).contains(&claim.timeout_minutes),
        "timeout_minutes must be between 1 and 60"
    );
    if let Some(image) = &claim.image {
        check_image(image)?;
    }
    let commands = STANDARD
        .decode(&claim.commands_b64)
        .map_err(|_| anyhow!("commands_b64 is not valid base64"))?;
    let mut env = BTreeMap::new();
    for (name, value) in &claim.env {
        check_env_name(name)?;
        ensure!(!value.contains('\0'), "variable {name} contains a NUL byte");
        env.insert(name.clone(), Zeroizing::new(value.as_bytes().to_vec()));
    }
    for (name, value) in secrets {
        check_env_name(name)?;
        env.insert(name.clone(), value.clone());
    }
    ensure!(
        !claim.id_token.contains('\0'),
        "id_token contains a NUL byte"
    );
    env.insert(
        "GITFACET_ID_TOKEN".into(),
        Zeroizing::new(claim.id_token.as_bytes().to_vec()),
    );
    Ok(JobSpec {
        clone_url,
        timeout_minutes: claim.timeout_minutes,
        image: claim.image.clone(),
        commands,
        env: env.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_require_https_except_loopback_or_explicit_flag() {
        for ok in [
            "https://gitfacet.com",
            "http://127.0.0.1:8080",
            "http://localhost:3000",
            "http://[::1]:3000",
        ] {
            assert!(check_url(ok, false).is_ok(), "{ok}");
        }
        for bad in [
            "http://gitfacet.com",
            "http://localhost.evil.test",
            "ftp://gitfacet.com",
            "file:///etc/passwd",
            "https://user:pw@gitfacet.com",
        ] {
            assert!(check_url(bad, false).is_err(), "{bad}");
        }
        assert!(check_url("http://control.internal", true).is_ok());
        assert!(check_url("file:///etc/passwd", true).is_err());
    }

    #[test]
    fn env_names_follow_the_contract_and_reserved_names_are_refused() {
        let longest = "A".repeat(64);
        for ok in ["A", "DATABASE_URL", "K8S_TOKEN", "GITLAB_TOKEN", &longest] {
            assert!(check_env_name(ok).is_ok(), "{ok}");
        }
        let too_long = "A".repeat(65);
        for bad in [
            "",
            "a",
            "1A",
            "_A",
            "A-B",
            "A=B",
            "A\n",
            "É",
            &too_long,
            "GITFACET_ID_TOKEN",
            "GITHUB_TOKEN",
            "PATH",
            "HOME",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "BASH_ENV",
            "BASHOPTS",
            "GIT_CONFIG_COUNT",
            "HTTPS_PROXY",
            "NO_PROXY",
            "SHELLOPTS",
        ] {
            assert!(check_env_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn images_cannot_be_options_or_contain_whitespace() {
        assert!(check_image("ghcr.io/acme/ci@sha256:abc").is_ok());
        for bad in ["", "--privileged", "a b", "a\nb", "a\u{7f}"] {
            assert!(check_image(bad).is_err(), "{bad:?}");
        }
    }
}
