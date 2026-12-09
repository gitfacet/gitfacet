//! Jetons enregistrés, un par passerelle, dans `hosts.json` (droits 0600).
//!
//! Emplacement : `$GF_CONFIG_DIR`, sinon `$XDG_CONFIG_HOME/gitfacet`, sinon
//! `~/.config/gitfacet`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Host {
    pub issuer: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    pub token_endpoint: String,
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// Passerelles connues, indexées par leur origine (`https://hôte[:port]`).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub hosts: BTreeMap<String, Host>,
}

pub fn config_dir() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("GF_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d).join("gitfacet"));
    }
    let home = std::env::var_os("HOME").context("HOME n'est pas défini")?;
    Ok(PathBuf::from(home).join(".config").join("gitfacet"))
}

fn path() -> Result<PathBuf> {
    Ok(config_dir()?.join("hosts.json"))
}

impl Store {
    pub fn load() -> Result<Self> {
        let p = path()?;
        match fs::read(&p) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("lecture de {}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(e).with_context(|| format!("lecture de {}", p.display())),
        }
    }

    /// Écriture atomique (fichier temporaire puis renommage), lisible par son seul propriétaire.
    pub fn save(&self) -> Result<()> {
        let p = path()?;
        let dir = p.parent().unwrap();
        fs::create_dir_all(dir).with_context(|| format!("création de {}", dir.display()))?;
        let tmp = dir.join(format!(".hosts.json.{}", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("écriture de {}", tmp.display()))?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &p).with_context(|| format!("écriture de {}", p.display()))?;
        Ok(())
    }
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost")
}

/// Origine d'une adresse : `schéma://hôte[:port]`, port seulement s'il n'est pas celui par
/// défaut (c'est la forme que git donne à l'assistant d'identifiants). https obligatoire,
/// sauf http sur la boucle locale (instance de développement).
pub fn origin(raw: &str) -> Result<String> {
    let raw = raw.trim();
    // Hôte seul (`git.acme.test`) : https implicite, comme `gh auth login --hostname`.
    let full = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let u = Url::parse(&full).with_context(|| format!("adresse invalide : {raw}"))?;
    let host = u
        .host_str()
        .with_context(|| format!("adresse sans hôte : {raw}"))?;
    match u.scheme() {
        "https" => {}
        "http" if is_loopback(host) => {}
        "http" => bail!("adresse en http refusée (https obligatoire hors de localhost) : {raw}"),
        s => bail!("schéma {s} non pris en charge : {raw}"),
    }
    if !u.username().is_empty() || u.password().is_some() {
        bail!("l'adresse ne doit pas contenir d'identifiants : {raw}");
    }
    Ok(match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(
            origin("https://Git.Acme.test").unwrap(),
            "https://git.acme.test"
        );
        assert_eq!(
            origin("https://git.acme.test/").unwrap(),
            "https://git.acme.test"
        );
        assert_eq!(
            origin("https://git.acme.test/acme/brain.git").unwrap(),
            "https://git.acme.test"
        );
        assert_eq!(
            origin("https://git.acme.test:443").unwrap(),
            "https://git.acme.test"
        );
        assert_eq!(
            origin("https://git.acme.test:8443").unwrap(),
            "https://git.acme.test:8443"
        );
        assert_eq!(
            origin("http://localhost:8080").unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            origin("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(origin("http://git.acme.test").is_err());
        assert!(origin("ssh://git.acme.test").is_err());
        assert!(origin("https://u:p@git.acme.test").is_err());
        assert_eq!(origin("git.acme.test").unwrap(), "https://git.acme.test");
        assert!(origin("https://").is_err());
    }
}
