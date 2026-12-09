//! Configuration par variables d'environnement.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;

#[derive(Debug, Clone)]
pub struct Config {
    /// Adresse d'écoute de la passerelle.
    pub listen: SocketAddr,
    /// URL de josh-proxy, joignable uniquement par la passerelle (ex. `http://127.0.0.1:8000`).
    pub josh_url: String,
    /// Chemin du dépôt chez l'upstream de Josh, sans `.git` (ex. `etdej/git-acl-demo`).
    pub repo: String,
    /// Branche qui porte les règles.
    pub branch: String,
    /// Dossier de travail (dépôt nu qui contient les règles).
    pub state_dir: PathBuf,
    /// Âge maximal des règles en cache avant un nouveau fetch.
    pub acl_ttl: Duration,
    /// En-tête `Authorization` envoyé à Josh (identifiants de service vers l'upstream).
    pub upstream_auth: Option<String>,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let repo =
            var("GITACL_REPO").context("GITACL_REPO est obligatoire (ex. etdej/git-acl-demo)")?;
        let repo = repo.trim_matches('/').trim_end_matches(".git").to_string();
        if repo.is_empty()
            || repo.contains(':')
            || repo.split('/').any(|s| s.is_empty() || s == "..")
        {
            bail!("GITACL_REPO invalide : {repo:?}");
        }
        let upstream_auth = match (var("GITACL_UPSTREAM_USER"), var("GITACL_UPSTREAM_TOKEN")) {
            (_, None) => None,
            (user, Some(token)) => {
                let user = user.unwrap_or_else(|| "x-access-token".into());
                let raw = format!("{user}:{token}");
                Some(format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(raw)
                ))
            }
        };
        Ok(Config {
            listen: var("GITACL_LISTEN")
                .unwrap_or_else(|| "0.0.0.0:8080".into())
                .parse()?,
            josh_url: var("GITACL_JOSH_URL")
                .unwrap_or_else(|| "http://127.0.0.1:8000".into())
                .trim_end_matches('/')
                .to_string(),
            repo,
            branch: var("GITACL_BRANCH").unwrap_or_else(|| "main".into()),
            state_dir: var("GITACL_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("git-acl")),
            acl_ttl: Duration::from_secs(
                var("GITACL_ACL_TTL_SECS")
                    .map(|s| s.parse())
                    .transpose()?
                    .unwrap_or(5),
            ),
            upstream_auth,
        })
    }

    /// URL Josh du dépôt filtré : `{josh}/{repo}.git{filter}.git`.
    pub fn josh_repo_url(&self, filter: &str) -> String {
        format!("{}/{}.git{}.git", self.josh_url, self.repo, filter)
    }
}
