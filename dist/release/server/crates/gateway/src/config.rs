//! Configuration par variables d'environnement.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use base64::Engine;

use crate::limits::LimitsConfig;
use crate::secret::Secret;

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
    pub upstream_auth: Option<Secret>,
    /// Taille maximale d'un fichier poussé (100 Mio par défaut, limite de GitHub).
    pub max_file_bytes: u64,
    /// Taille maximale d'un push décompressé (256 Mio par défaut).
    pub max_push_bytes: u64,
    /// Limites de ressources (pushs simultanés, connexions, durées, débit).
    pub limits: LimitsConfig,
    /// Adresse publique de la passerelle (`PUBLIC_URL`, sans `/` final) ; obligatoire en `oidc`.
    pub public_url: Option<String>,
    /// Dossier de josh en mode tout-en-un (`GITACL_JOSH_LOCAL_DIR`) : `/ready` y compte les
    /// paquets d'objets.
    pub josh_local_dir: Option<PathBuf>,
}

/// Taille maximale d'un fichier par défaut : 100 Mio.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 104_857_600;
/// Taille maximale d'un push par défaut : 256 Mio (SEC-04).
pub const DEFAULT_MAX_PUSH_BYTES: u64 = 268_435_456;

/// `o/r` à partir de `o/r`, `o/r.git`, `https://github.com/o/r(.git)` ou `git@github.com:o/r.git`.
pub fn normalize_repo(raw: &str) -> String {
    let mut r = raw.trim();
    for prefix in ["https://", "http://"] {
        if let Some(rest) = r.strip_prefix(prefix) {
            r = rest.split_once('/').map_or("", |(_, path)| path);
        }
    }
    if let Some(rest) = r.strip_prefix("git@") {
        r = rest.split_once(':').map_or("", |(_, path)| path);
    }
    r.trim_matches('/').trim_end_matches(".git").to_string()
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Configuration à partir d'une fonction de lecture des variables (tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |name: &str| get(name).filter(|v| !v.is_empty());
        let repo = var("GITACL_REPO")
            .or_else(|| var("GITHUB_REPO"))
            .context("GITACL_REPO (ou GITHUB_REPO) est obligatoire (ex. etdej/git-acl-demo)")?;
        let repo = normalize_repo(&repo);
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
        let token = var("GITACL_UPSTREAM_TOKEN").or_else(|| var("GITHUB_TOKEN"));
        let upstream_auth = match (var("GITACL_UPSTREAM_USER"), token) {
            (_, None) => None,
            (user, Some(token)) => {
                let user = user.unwrap_or_else(|| "x-access-token".into());
                let raw = format!("{user}:{token}");
                Some(Secret::new(format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(raw)
                )))
            }
        };
        let listen = match (var("GITACL_LISTEN"), var("PORT")) {
            (Some(l), _) => l,
            (None, Some(port)) => format!("0.0.0.0:{port}"),
            (None, None) => "0.0.0.0:8080".into(),
        };
        let bytes = |name: &str, default: u64| -> Result<u64> {
            match var(name) {
                None => Ok(default),
                Some(v) => match v.trim().parse::<u64>() {
                    Ok(n) if n > 0 => Ok(n),
                    _ => bail!("{name} invalide : {v:?} (nombre d'octets attendu)"),
                },
            }
        };
        Ok(Config {
            listen: listen
                .parse()
                .with_context(|| format!("adresse d'écoute invalide : {listen:?}"))?,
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
            max_file_bytes: bytes("GITACL_MAX_FILE_BYTES", DEFAULT_MAX_FILE_BYTES)?,
            max_push_bytes: bytes("GITACL_MAX_PUSH_BYTES", DEFAULT_MAX_PUSH_BYTES)?,
            limits: LimitsConfig::from_lookup(var)?,
            public_url: var("PUBLIC_URL").map(|u| u.trim().trim_end_matches('/').to_string()),
            josh_local_dir: var("GITACL_JOSH_LOCAL_DIR").map(PathBuf::from),
        })
    }

    /// Dossier d'état privé (SEC-20) : créé ou ramené en 0700, refusé s'il est un lien
    /// symbolique ou appartient à un autre utilisateur. Les restes
    /// de pushs d'une exécution précédente (`pushes/`) sont supprimés (SEC-05).
    pub fn prepare_state_dir(&self) -> Result<()> {
        private_dir(&self.state_dir)?;
        let pushes = self.state_dir.join("pushes");
        if let Ok(meta) = std::fs::symlink_metadata(&pushes) {
            if meta.file_type().is_symlink() {
                bail!("{} est un lien symbolique : refusé", pushes.display());
            }
            let r = if meta.is_dir() {
                std::fs::remove_dir_all(&pushes)
            } else {
                std::fs::remove_file(&pushes)
            };
            r.with_context(|| format!("nettoyage de {}", pushes.display()))?;
        }
        private_dir(&pushes)
    }

    /// URL Josh du dépôt filtré, épinglée sur le commit `head` : `{josh}/{repo}.git@{head}{filter}.git`.
    pub fn josh_pinned_url(&self, head: &str, filter: &str) -> String {
        format!("{}/{}.git@{}{}.git", self.josh_url, self.repo, head, filter)
    }
}

/// Crée `dir` en 0700 s'il manque, puis vérifie qu'il est un vrai dossier (pas un lien
/// symbolique) à l'utilisateur courant ; ses droits sont ramenés à 0700.
pub fn private_dir(dir: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if std::fs::symlink_metadata(dir).is_err() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("création de {}", dir.display()))?;
    }
    let meta = std::fs::symlink_metadata(dir).with_context(|| format!("{}", dir.display()))?;
    if meta.file_type().is_symlink() {
        bail!("{} est un lien symbolique : refusé", dir.display());
    }
    if !meta.is_dir() {
        bail!("{} n'est pas un dossier", dir.display());
    }
    // SAFETY : geteuid n'a ni argument ni effet de bord.
    let me = unsafe { libc_geteuid() };
    if meta.uid() != me {
        bail!(
            "{} appartient à l'utilisateur {}, pas à l'utilisateur courant {me}",
            dir.display(),
            meta.uid()
        );
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode != 0o700 {
        // Dossier à nous mais trop ouvert (ex. créé par `mkdir` avec umask 022) : resserré.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("passage en 0700 de {}", dir.display()))?;
        tracing::warn!("{} : droits {mode:o} resserrés en 0700", dir.display());
    }
    Ok(())
}

extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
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
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_push_bytes: DEFAULT_MAX_PUSH_BYTES,
            limits: LimitsConfig::default(),
            public_url: None,
            josh_local_dir: None,
        };
        assert_eq!(
            cfg.josh_pinned_url("ab", ":exclude[::rh/]"),
            "http://josh:8000/private/depot.git@ab:exclude[::rh/].git"
        );
    }

    fn cfg(vars: &[(&str, &str)]) -> Result<Config> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(move |n| vars.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone()))
    }

    #[test]
    fn listen_address_falls_back_to_port() {
        let c = cfg(&[("GITACL_REPO", "o/r")]).unwrap();
        assert_eq!(c.listen, "0.0.0.0:8080".parse().unwrap());
        let c = cfg(&[("GITACL_REPO", "o/r"), ("PORT", "4321")]).unwrap();
        assert_eq!(c.listen, "0.0.0.0:4321".parse().unwrap());
        let c = cfg(&[
            ("GITACL_REPO", "o/r"),
            ("PORT", "4321"),
            ("GITACL_LISTEN", "127.0.0.1:9"),
        ])
        .unwrap();
        assert_eq!(c.listen, "127.0.0.1:9".parse().unwrap());
        assert!(cfg(&[("GITACL_REPO", "o/r"), ("PORT", "x")]).is_err());
    }

    #[test]
    fn repo_from_github_repo() {
        for raw in [
            "o/r",
            "o/r.git",
            "https://github.com/o/r.git",
            "https://github.com/o/r",
            "git@github.com:o/r.git",
            "/o/r/",
        ] {
            let c = cfg(&[("GITHUB_REPO", raw)]).unwrap();
            assert_eq!(c.repo, "o/r", "{raw}");
        }
        let c = cfg(&[("GITACL_REPO", "a/b"), ("GITHUB_REPO", "o/r")]).unwrap();
        assert_eq!(c.repo, "a/b");
        assert!(cfg(&[]).is_err());
        assert!(cfg(&[("GITHUB_REPO", "https://github.com/")]).is_err());
        assert!(cfg(&[("GITHUB_REPO", "o/../r")]).is_err());
    }

    #[test]
    fn upstream_token_from_github_token() {
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let c = cfg(&[("GITACL_REPO", "o/r"), ("GITHUB_TOKEN", "ghs_x")]).unwrap();
        assert_eq!(
            c.upstream_auth.as_ref().map(Secret::expose),
            Some(format!("Basic {}", b64("x-access-token:ghs_x")).as_str())
        );
        let c = cfg(&[
            ("GITACL_REPO", "o/r"),
            ("GITHUB_TOKEN", "ghs_x"),
            ("GITACL_UPSTREAM_TOKEN", "t"),
            ("GITACL_UPSTREAM_USER", "svc"),
        ])
        .unwrap();
        assert_eq!(
            c.upstream_auth.as_ref().map(Secret::expose),
            Some(format!("Basic {}", b64("svc:t")).as_str())
        );
        let c = cfg(&[("GITACL_REPO", "o/r")]).unwrap();
        assert!(c.upstream_auth.is_none());
    }

    #[test]
    fn size_limits() {
        let c = cfg(&[("GITACL_REPO", "o/r")]).unwrap();
        assert_eq!(c.max_file_bytes, 104_857_600);
        assert_eq!(c.max_push_bytes, 268_435_456);
        let c = cfg(&[
            ("GITACL_REPO", "o/r"),
            ("GITACL_MAX_FILE_BYTES", "1048576"),
            ("GITACL_MAX_PUSH_BYTES", "4096"),
        ])
        .unwrap();
        assert_eq!(c.max_file_bytes, 1_048_576);
        assert_eq!(c.max_push_bytes, 4096);
        assert!(cfg(&[("GITACL_REPO", "o/r"), ("GITACL_MAX_FILE_BYTES", "-1")]).is_err());
        assert!(cfg(&[("GITACL_REPO", "o/r"), ("GITACL_MAX_PUSH_BYTES", "0")]).is_err());
    }

    #[test]
    fn state_dir_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("git-acl-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut c = cfg(&[("GITACL_REPO", "o/r")]).unwrap();
        c.state_dir = root.join("s");
        c.prepare_state_dir().unwrap();
        let mode = std::fs::metadata(&c.state_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        // Restes d'un push interrompu : supprimés au démarrage.
        std::fs::create_dir_all(c.state_dir.join("pushes/123-0-1/objects")).unwrap();
        c.prepare_state_dir().unwrap();
        assert_eq!(
            std::fs::read_dir(c.state_dir.join("pushes"))
                .unwrap()
                .count(),
            0
        );
        let mode = std::fs::metadata(c.state_dir.join("pushes"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        // Droits trop larges : ramenés à 0700.
        std::fs::set_permissions(&c.state_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        c.prepare_state_dir().unwrap();
        let mode = std::fs::metadata(&c.state_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        // Lien symbolique : refus.
        std::os::unix::fs::symlink(&c.state_dir, root.join("lien")).unwrap();
        c.state_dir = root.join("lien");
        assert!(c.prepare_state_dir().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upstream_auth_is_never_printed() {
        let c = cfg(&[
            ("GITACL_REPO", "o/r"),
            ("GITACL_UPSTREAM_TOKEN", "SECRET-X"),
        ])
        .unwrap();
        assert!(!format!("{c:?}").contains("SECRET"));
        assert!(!format!("{c:?}").contains("U0VDUkVU"));
    }
}
