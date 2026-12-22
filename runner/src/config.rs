//! Runner identity on disk: one 0600 JSON file, written atomically.
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::protocol::Registration;
use crate::runner::RegisterOptions;

/// No `Debug`: this holds private keys.
#[derive(Serialize, Deserialize)]
pub struct Config {
    pub url: String,
    pub name: String,
    pub runner_id: String,
    pub pool_id: String,
    pub workspace_id: String,
    pub poll_interval_ms: u64,
    pub ephemeral: bool,
    pub labels: Vec<String>,
    #[serde(default)]
    pub allow_insecure_http: bool,
    pub signing_private_key_b64: Zeroizing<String>,
    pub encryption_private_key_b64: Zeroizing<String>,
}

/// Ed25519 signs requests, X25519 opens sealed secrets. Both are wiped on drop.
pub struct Keys {
    pub signing: ed25519_dalek::SigningKey,
    pub encryption: crypto_box::SecretKey,
}

impl Keys {
    pub fn generate() -> Result<Self> {
        let mut signing = Zeroizing::new([0u8; 32]);
        let mut encryption = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *signing).map_err(|e| anyhow!("system randomness: {e}"))?;
        getrandom::fill(&mut *encryption).map_err(|e| anyhow!("system randomness: {e}"))?;
        Ok(Self {
            signing: ed25519_dalek::SigningKey::from_bytes(&signing),
            encryption: crypto_box::SecretKey::from(*encryption),
        })
    }

    pub fn signing_public_b64(&self) -> String {
        STANDARD.encode(self.signing.verifying_key().as_bytes())
    }

    pub fn encryption_public_b64(&self) -> String {
        STANDARD.encode(self.encryption.public_key().as_bytes())
    }
}

fn decode_key(encoded: &str) -> Result<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(
        STANDARD
            .decode(encoded)
            .map_err(|_| anyhow!("invalid key in the runner configuration"))?,
    );
    let mut key = Zeroizing::new([0u8; 32]);
    if bytes.len() != key.len() {
        bail!("invalid key in the runner configuration");
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}

impl Config {
    pub fn new(
        url: String,
        options: RegisterOptions,
        registration: Registration,
        keys: &Keys,
    ) -> Self {
        let signing = Zeroizing::new(keys.signing.to_bytes());
        let encryption = Zeroizing::new(keys.encryption.to_bytes());
        Self {
            url,
            name: options.name,
            runner_id: registration.runner_id,
            pool_id: registration.pool_id,
            workspace_id: registration.workspace_id,
            poll_interval_ms: registration.poll_interval_ms,
            ephemeral: options.ephemeral,
            labels: options.labels,
            allow_insecure_http: options.allow_insecure_http,
            signing_private_key_b64: Zeroizing::new(STANDARD.encode(*signing)),
            encryption_private_key_b64: Zeroizing::new(STANDARD.encode(*encryption)),
        }
    }

    pub fn keys(&self) -> Result<Keys> {
        let signing = decode_key(&self.signing_private_key_b64)?;
        let encryption = decode_key(&self.encryption_private_key_b64)?;
        Ok(Keys {
            signing: ed25519_dalek::SigningKey::from_bytes(&signing),
            encryption: crypto_box::SecretKey::from(*encryption),
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path)
                .with_context(|| {
                    format!(
                        "cannot read {}: run `gfct-runner register` first",
                        path.display()
                    )
                })?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                bail!(
                    "{} is accessible to other users (mode {:o}): run `chmod 600` on it",
                    path.display(),
                    mode & 0o777
                );
            }
        }
        let text = Zeroizing::new(
            std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?,
        );
        serde_json::from_str(&text)
            .map_err(|_| anyhow!("{} is not a valid runner configuration", path.display()))
    }
}

/// Destination opened before registration, so an unwritable path never wastes a registration token.
pub struct PendingConfig {
    file: NamedTempFile,
    path: PathBuf,
}

impl PendingConfig {
    pub fn create(path: &Path) -> Result<Self> {
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let mut dirs = std::fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
        dirs.create(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600));
        let file = builder
            .prefix(".gfct-runner-")
            .tempfile_in(parent)
            .with_context(|| format!("cannot write in {}", parent.display()))?;
        Ok(Self {
            file,
            path: path.to_owned(),
        })
    }

    pub fn save(mut self, config: &Config) -> Result<()> {
        let text = Zeroizing::new(serde_json::to_vec_pretty(config)?);
        self.file.write_all(&text)?;
        self.file.as_file().sync_all()?;
        self.file
            .persist(&self.path)
            .with_context(|| format!("cannot write {}", self.path.display()))?;
        Ok(())
    }
}

/// `$XDG_CONFIG_HOME/gfct-runner/config.json`, or the same under `~/.config`.
pub fn default_path() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set: use --config")?)
            .join(".config"),
    };
    Ok(base.join("gfct-runner").join("config.json"))
}
