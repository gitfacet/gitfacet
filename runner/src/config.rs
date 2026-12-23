//! Private files on disk, 0600 and written atomically: the runner's identity and the pool key.
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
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
    /// A new signing key, with the pool's encryption key or a new one.
    pub fn generate(pool_key: Option<crypto_box::SecretKey>) -> Result<Self> {
        let encryption = match pool_key {
            Some(key) => key,
            None => crypto_box::SecretKey::from(*random_key()?),
        };
        Ok(Self {
            signing: ed25519_dalek::SigningKey::from_bytes(&*random_key()?),
            encryption,
        })
    }

    pub fn signing_public_b64(&self) -> String {
        STANDARD.encode(self.signing.verifying_key().as_bytes())
    }

    pub fn encryption_public_b64(&self) -> String {
        STANDARD.encode(self.encryption.public_key().as_bytes())
    }
}

fn random_key() -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *key).map_err(|e| anyhow!("system randomness: {e}"))?;
    Ok(key)
}

fn decode_key(encoded: &str) -> Option<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(STANDARD.decode(encoded).ok()?);
    let mut key = Zeroizing::new([0u8; 32]);
    if bytes.len() != key.len() {
        return None;
    }
    key.copy_from_slice(&bytes);
    Some(key)
}

/// Creates the X25519 key shared by the runners of a pool, and returns its public half in base64.
pub fn create_pool_key(path: &Path) -> Result<String> {
    let key = random_key()?;
    let mut text = Zeroizing::new(STANDARD.encode(*key));
    text.push('\n');
    PrivateFile::create(path)?.save_new(text.as_bytes())?;
    Ok(STANDARD.encode(crypto_box::SecretKey::from(*key).public_key().as_bytes()))
}

pub fn load_pool_key(path: &Path) -> Result<crypto_box::SecretKey> {
    let file = File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    check_private(&file, path, true)?;
    // A key is 44 characters: the limit only stops a wrong path from filling the memory.
    let mut text = Zeroizing::new(String::with_capacity(1024));
    file.take(1024)
        .read_to_string(&mut text)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let key = decode_key(text.trim()).with_context(|| {
        format!(
            "{} is not a key made by `gfct-runner keygen-encryption`",
            path.display()
        )
    })?;
    Ok(crypto_box::SecretKey::from(*key))
}

/// Checks the open file, not its path, so that it cannot be swapped in between.
fn check_private(file: &File, path: &Path, allow_mounted_secret: bool) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        // SAFETY: geteuid has no arguments and cannot fail.
        let euid = unsafe { libc::geteuid() };
        let mode = meta.mode() & 0o777;
        if mode & 0o077 != 0 && !(allow_mounted_secret && is_mounted_secret(mode, meta.uid(), euid))
        {
            bail!(
                "{} is accessible to other users (mode {mode:o}): run `chmod 600` on it",
                path.display()
            );
        }
    }
    Ok(())
}

/// Kubernetes gives a Secret volume to root and adds group read for the pod's `fsGroup`, whatever
/// `defaultMode` says. The reader cannot change that, and only root chose who is in the group.
#[cfg(unix)]
fn is_mounted_secret(mode: u32, owner: u32, euid: u32) -> bool {
    owner == 0 && euid != 0 && mode & 0o037 == 0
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
        let decode = |key: &str| decode_key(key).context("invalid key in the runner configuration");
        let signing = decode(&self.signing_private_key_b64)?;
        let encryption = decode(&self.encryption_private_key_b64)?;
        Ok(Keys {
            signing: ed25519_dalek::SigningKey::from_bytes(&signing),
            encryption: crypto_box::SecretKey::from(*encryption),
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut file = File::open(path).with_context(|| {
            format!(
                "cannot read {}: run `gfct-runner register` first",
                path.display()
            )
        })?;
        check_private(&file, path, false)?;
        let mut text = Zeroizing::new(String::new());
        file.read_to_string(&mut text)
            .with_context(|| format!("cannot read {}", path.display()))?;
        serde_json::from_str(&text)
            .map_err(|_| anyhow!("{} is not a valid runner configuration", path.display()))
    }
}

/// A 0600 file that appears at its path complete, or not at all.
///
/// Created before registration, so an unwritable path never wastes a registration token.
pub struct PrivateFile {
    file: NamedTempFile,
    path: PathBuf,
}

impl PrivateFile {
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

    fn write(&mut self, content: &[u8]) -> Result<()> {
        self.file.write_all(content)?;
        self.file.as_file().sync_all()?;
        Ok(())
    }

    /// Replaces the file at this path.
    pub fn save(mut self, content: &[u8]) -> Result<()> {
        self.write(content)?;
        self.file
            .persist(&self.path)
            .with_context(|| format!("cannot write {}", self.path.display()))?;
        Ok(())
    }

    /// Refuses to replace a file: losing a pool key makes the pool's secrets unreadable.
    pub fn save_new(mut self, content: &[u8]) -> Result<()> {
        self.write(content)?;
        match self.file.persist_noclobber(&self.path) {
            Ok(_) => Ok(()),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
                bail!("{} already exists: it was not changed", self.path.display())
            }
            Err(e) => Err(e.error).with_context(|| format!("cannot write {}", self.path.display())),
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_a_secret_mounted_by_root_may_be_group_readable() {
        let user = 10001;
        assert!(is_mounted_secret(0o440, 0, user));
        assert!(is_mounted_secret(0o640, 0, user));
        for (mode, owner, euid) in [
            (0o444, 0, user),    // everyone
            (0o460, 0, user),    // group can write
            (0o440, user, user), // the reader can fix its own file
            (0o440, 502, user),  // another user
            (0o440, 0, 0),       // root can fix it too
        ] {
            assert!(!is_mounted_secret(mode, owner, euid), "{mode:o} {owner}");
        }
    }

    #[test]
    fn a_pool_key_is_exactly_32_bytes_of_base64() {
        assert!(decode_key(&STANDARD.encode([1u8; 32])).is_some());
        for bad in [
            String::new(),
            "not base64".into(),
            STANDARD.encode([1u8; 31]),
        ] {
            assert!(decode_key(&bad).is_none(), "{bad}");
        }
    }
}
