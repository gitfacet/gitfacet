//! Configuration par variables d'environnement.

use std::net::SocketAddr;
use std::path::PathBuf;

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
    /// Seule branche servie ; elle porte aussi les règles.
    pub branch: String,
    /// Dossier de travail (dépôt nu qui contient les règles).
    pub state_dir: PathBuf,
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
        let branch = var("GITACL_BRANCH").unwrap_or_else(|| "main".into());
        if !valid_branch(&branch) {
            bail!("GITACL_BRANCH invalide : {branch:?}");
        }
        if var("GITACL_ACL_TTL_SECS").is_some() {
            tracing::warn!(
                "GITACL_ACL_TTL_SECS est ignorée : les règles sont lues au commit servi, sans durée de vie"
            );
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
            branch,
            state_dir: var("GITACL_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("git-acl")),
            upstream_auth,
        })
    }

    /// URL Josh du dépôt filtré, épinglée sur le commit `head` : `{josh}/{repo}.git@{head}{filter}.git`.
    pub fn josh_pinned_url(&self, head: &str, filter: &str) -> String {
        format!("{}/{}.git@{}{}.git", self.josh_url, self.repo, head, filter)
    }
}

/// Nom de branche sans caractère qui puisse sortir d'une adresse ou d'une requête GraphQL.
pub fn valid_branch(b: &str) -> bool {
    !b.is_empty()
        && !b.starts_with(['-', '/', '_'])
        && !b.ends_with('/')
        && !b
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == ".." || s.ends_with(".lock"))
        && b.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names() {
        for ok in ["main", "prod", "release/2026", "v1.2_x"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for ko in [
            "", "-x", "a//b", "a/../b", "x\"y", "a b", "/main", "main/", "_h", "x.lock",
        ] {
            assert!(!valid_branch(ko), "{ko}");
        }
    }

    #[test]
    fn pinned_url() {
        let cfg = Config {
            listen: "127.0.0.1:1".parse().unwrap(),
            josh_url: "http://josh:8000".into(),
            repo: "private/depot".into(),
            branch: "main".into(),
            state_dir: PathBuf::from("/tmp/x"),
            upstream_auth: None,
        };
        assert_eq!(
            cfg.josh_pinned_url("ab", ":exclude[::rh/]"),
            "http://josh:8000/private/depot.git@ab:exclude[::rh/].git"
        );
    }
}
