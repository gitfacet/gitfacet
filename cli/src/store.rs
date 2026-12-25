//! Stored tokens, one per gateway origin, in `hosts.json` (mode 0600, directory 0700).
//!
//! Location: `$GF_CONFIG_DIR`, else `$XDG_CONFIG_HOME/gitfacet`, else `~/.config/gitfacet`.
//!
//! Writes are atomic (randomly named temp file created with `create_new`, never through a
//! symlink, synced then renamed). Every read -> modify -> write sequence runs under the
//! exclusive `hosts.json.lock` lock (see [`Store::lock`]) so concurrent `gfct` processes
//! invoked by git never lose a refreshed token.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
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
    /// Service account signed in with client credentials: `client_id` is its GitFacet client ID,
    /// `token_endpoint` the client credentials endpoint, `client_secret` set only when it was given
    /// with `--client-secret` (one from `GITFACET_CLIENT_SECRET` is never stored).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub client_credentials: bool,
    /// Origin of the web API (`https://app.example`) that `api_token` is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
    /// Token for the web API (`gfct workspace`, `gfct admin`…): never valid for Git.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_token: Option<String>,
    /// Expiry of `api_token`, in seconds since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_token_exp: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HostEntry {
    #[serde(default)]
    pub active: Option<String>,
    pub profiles: BTreeMap<String, Host>,
}

pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 64
        && name.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

pub fn default_profile_name(email: Option<&str>) -> String {
    let sanitized: String = email
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    if sanitized.is_empty() {
        "default".to_string()
    } else if sanitized.chars().count() <= 64 {
        sanitized
    } else {
        let prefix: String = sanitized.chars().take(55).collect();
        let digest = Sha256::digest(sanitized.as_bytes());
        let suffix: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
        format!("{prefix}-{suffix}")
    }
}

/// Known gateways indexed by their origin (`https://host[:port]`).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub hosts: BTreeMap<String, HostEntry>,
}

pub fn config_dir() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("GF_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d).join("gitfacet"));
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config").join("gitfacet"))
}

fn path() -> Result<PathBuf> {
    Ok(config_dir()?.join("hosts.json"))
}

/// Creates the directory with mode 0700, or tightens it to 0700 if more permissive.
pub(crate) fn ensure_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.is_dir() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
        }
        let meta = fs::symlink_metadata(dir).with_context(|| format!("{}", dir.display()))?;
        if meta.file_type().is_symlink() {
            // A symlink to an owned directory is allowed; its permissions are checked.
            let target = fs::metadata(dir).with_context(|| format!("{}", dir.display()))?;
            if !target.is_dir() {
                bail!("{} is not a directory", dir.display());
            }
        }
        let mode = fs::metadata(dir)?.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
                .with_context(|| format!("setting permissions on {}", dir.display()))?;
        }
    }
    #[cfg(not(unix))]
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(())
}

/// If `hosts.json` is group- or world-accessible, tighten to 0600 and warn.
#[cfg(unix)]
fn tighten_file(p: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("{}", p.display())),
    };
    if meta.file_type().is_symlink() {
        bail!("{} is a symlink: refused", p.display());
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        fs::set_permissions(p, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("setting permissions on {}", p.display()))?;
        eprintln!(
            "gfct: {} was accessible to other accounts (mode {mode:o}); tightened to 600",
            p.display()
        );
    }
    Ok(())
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("randomness unavailable: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Deterministic, collision-free, path-safe filename for a gateway origin's managed gitconfig.
///
/// Format: `<sanitized-origin>-<16-hex-sha256>.gitconfig`.
/// The slug keeps only lowercase ASCII letters, digits, single dots (never `..`), and single
/// hyphens (at most 64 bytes), and the 64-bit SHA-256 prefix of the exact origin prevents any
/// collision between distinct schemes, ports, IPv6 addresses, or punctuation.
pub fn origin_gitconfig_filename(origin: &str) -> String {
    let mut slug = String::with_capacity(origin.len().min(64));
    for c in origin.chars() {
        match c {
            'a'..='z' | '0'..='9' => slug.push(c),
            'A'..='Z' => slug.push(c.to_ascii_lowercase()),
            '.' => {
                if !slug.is_empty() && !slug.ends_with('.') && !slug.ends_with('-') {
                    slug.push('.');
                }
            }
            _ => {
                if slug.ends_with('.') {
                    slug.pop();
                }
                if !slug.is_empty() && !slug.ends_with('-') {
                    slug.push('-');
                }
            }
        }
    }
    if slug.len() > 64 {
        slug.truncate(64);
    }
    let slug = slug.trim_end_matches(['-', '.']);
    let slug = if slug.is_empty() { "origin" } else { slug };
    let digest = Sha256::digest(origin.as_bytes());
    let suffix: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{slug}-{suffix}.gitconfig")
}

/// Absolute path to the managed gitconfig file for `origin`:
/// `<config_dir>/git/<sanitized-origin>-<sha256>.gitconfig`.
pub fn origin_gitconfig_path(origin: &str) -> Result<PathBuf> {
    let dir = config_dir()?;
    let dir = if dir.is_absolute() {
        dir
    } else {
        std::env::current_dir()
            .context("resolving current directory")?
            .join(dir)
    };
    Ok(dir.join("git").join(origin_gitconfig_filename(origin)))
}

/// Atomic owner-only file write (mode 0600, parent directory 0700, never through a symlink).
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().context("target directory not found")?;
    ensure_dir(dir)?;
    write_atomic_file(path, contents, false)
}

/// Hooks live in user-managed directories. Preserve their directory permissions
/// and publish the executable mode together with the new contents.
pub(crate) fn write_hook(path: &Path, contents: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().context("missing hooks directory")?)?;
    write_atomic_file(path, contents, true)
}

fn write_atomic_file(path: &Path, contents: &[u8], _executable: bool) -> Result<()> {
    let dir = path.parent().context("target directory not found")?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("target path has no file name")?;
    let tmp = dir.join(format!(".{file_name}.{}.tmp", random_hex(16)?));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts
        .open(&tmp)
        .with_context(|| format!("writing {}", tmp.display()))?;
    let written = (|| -> Result<()> {
        f.write_all(contents)?;
        #[cfg(unix)]
        if _executable {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        f.sync_all()?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e.context(format!("writing {}", tmp.display())));
    }
    if let Ok(m) = fs::symlink_metadata(path) {
        if m.file_type().is_symlink() {
            let _ = fs::remove_file(&tmp);
            bail!("{} is a symlink: refused", path.display());
        }
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", path.display()));
    }
    Ok(())
}

/// Exclusive lock on `hosts.json.lock`, released on drop.
pub struct StoreLock {
    _file: fs::File,
}

impl Store {
    /// Acquires the exclusive (blocking) lock for the config directory.
    pub fn lock() -> Result<StoreLock> {
        let p = path()?;
        let dir = p.parent().context("config directory not found")?;
        ensure_dir(dir)?;
        let lock_path = dir.join("hosts.json.lock");
        let mut opts = fs::OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts
            .open(&lock_path)
            .with_context(|| format!("lock {}", lock_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            loop {
                // SAFETY: valid file descriptor owned by `file` for the duration of the call.
                let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
                if rc == 0 {
                    break;
                }
                let err = std::io::Error::last_os_error();
                if err.kind() != std::io::ErrorKind::Interrupted {
                    return Err(err).with_context(|| format!("lock {}", lock_path.display()));
                }
            }
        }
        Ok(StoreLock { _file: file })
    }

    pub fn load() -> Result<Self> {
        let p = path()?;
        #[cfg(unix)]
        tighten_file(&p)?;
        Self::read(&p)
    }

    /// Inspect gateway bindings without chmod or warnings during Git hooks and status.
    pub fn inspect() -> Result<Self> {
        let p = path()?;
        if p.is_symlink() {
            bail!("refusing symlinked store");
        }
        Self::read(&p)
    }

    fn read(p: &Path) -> Result<Self> {
        match fs::read(p) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).with_context(|| format!("reading {}", p.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    /// Atomic owner-only write. Caller holds [`Store::lock`].
    pub fn save(&self) -> Result<()> {
        let p = path()?;
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(&p, &bytes)
    }
}

pub fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1") || host.ends_with(".localhost")
}

/// Origin of a URL: `scheme://host[:port]`, omitting default ports (matching the form git
/// sends to credential helpers). HTTPS is required, except plain HTTP on loopback.
pub fn origin(raw: &str) -> Result<String> {
    let raw = raw.trim();
    // Bare hostname (`git.acme.test`): implicit HTTPS, like `gh auth login --hostname`.
    let full = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let u = Url::parse(&full).with_context(|| format!("invalid URL: {raw}"))?;
    let host = u
        .host_str()
        .with_context(|| format!("URL missing host: {raw}"))?;
    match u.scheme() {
        "https" => {}
        "http" if is_loopback(host) => {}
        "http" => bail!("plain http URL refused (https required off localhost): {raw}"),
        s => bail!("unsupported scheme {s}: {raw}"),
    }
    if !u.username().is_empty() || u.password().is_some() {
        bail!("URL must not contain credentials: {raw}");
    }
    Ok(match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct EnvGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        pub(crate) fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    pub(crate) fn set_config_dir(dir: &Path) -> EnvGuard {
        EnvGuard::set("GF_CONFIG_DIR", dir)
    }

    /// Tests share the process environment (`GF_CONFIG_DIR`, `GIT_CONFIG_GLOBAL`): serialize them.
    pub(crate) fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn temp_config_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "gfct-test-{tag}-{}-{}",
            std::process::id(),
            random_hex(4).unwrap()
        ))
    }

    fn sample() -> Store {
        let mut st = Store::default();
        let host = Host {
            issuer: "https://idp.acme.test".into(),
            client_id: "gfct".into(),
            client_secret: None,
            token_endpoint: "https://idp.acme.test/token".into(),
            id_token: Some("MARKER_ID_TOKEN".into()),
            refresh_token: None,
            email: None,
            ..Host::default()
        };
        let mut profiles = BTreeMap::new();
        profiles.insert("default".into(), host);
        st.hosts.insert(
            "https://git.acme.test".into(),
            HostEntry {
                active: Some("default".into()),
                profiles,
            },
        );
        st
    }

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
        assert!(origin("http://example.test").is_err());
        assert!(origin("ssh://git.acme.test").is_err());
        assert!(origin("https://u:p@git.acme.test").is_err());
        assert_eq!(origin("git.acme.test").unwrap(), "https://git.acme.test");
        assert!(origin("https://").is_err());
    }

    /// D1: directory created 0700 (or tightened to 0700), file 0600, no temp leftovers.
    #[cfg(unix)]
    #[test]
    fn d1_dir_0700_file_0600_atomic() {
        use std::os::unix::fs::PermissionsExt;
        let _g = env_lock();
        let dir = temp_config_dir("d1");
        let _env = set_config_dir(&dir);
        let _l = Store::lock().unwrap();
        sample().save().unwrap();
        let dmode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let fmode = fs::metadata(dir.join("hosts.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dmode, 0o700);
        assert_eq!(fmode, 0o600);

        // Overly permissive directory: tightened to 0700 on next write.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        sample().save().unwrap();
        let dmode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dmode, 0o700);

        // No temporary files left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        assert_eq!(
            Store::load().unwrap().hosts["https://git.acme.test"].profiles["default"].id_token,
            Some("MARKER_ID_TOKEN".into())
        );
        drop(_l);
        let _ = fs::remove_dir_all(&dir);
    }

    /// D1: `hosts.json` replaced by symlink -> write refused, target untouched.
    #[cfg(unix)]
    #[test]
    fn d1_refuses_symlinked_hosts_json() {
        let _g = env_lock();
        let dir = temp_config_dir("d1-link");
        let _env = set_config_dir(&dir);
        ensure_dir(&dir).unwrap();
        let victim = dir.join("victim.txt");
        fs::write(&victim, "intact").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("hosts.json")).unwrap();
        assert!(sample().save().is_err());
        assert!(Store::load().is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "intact");
        let _ = fs::remove_dir_all(&dir);
    }

    /// D2: overly permissive `hosts.json` is tightened to 0600 on read.
    #[cfg(unix)]
    #[test]
    fn d2_load_tightens_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let _g = env_lock();
        let dir = temp_config_dir("d2");
        let _env = set_config_dir(&dir);
        sample().save().unwrap();
        let p = dir.join("hosts.json");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        let st = Store::load().unwrap();
        assert!(st.hosts.contains_key("https://git.acme.test"));
        let fmode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(fmode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }

    /// D3: lock is exclusive across two descriptors (two `gfct` processes).
    #[cfg(unix)]
    #[test]
    fn d3_lock_is_exclusive() {
        use std::os::unix::io::AsRawFd;
        let _g = env_lock();
        let dir = temp_config_dir("d3");
        let _env = set_config_dir(&dir);
        let held = Store::lock().unwrap();
        let other = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("hosts.json.lock"))
            .unwrap();
        // SAFETY: valid descriptor owned by `other`.
        let rc = unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, -1, "lock should be held");
        drop(held);
        // SAFETY: same.
        let rc = unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0, "lock should be free");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_profile_name_bounds_long_emails() {
        let long_a = format!("{}1@example.test", "a".repeat(66));
        let long_b = format!("{}2@example.test", "a".repeat(66));
        let name_a = default_profile_name(Some(&long_a));
        let name_b = default_profile_name(Some(&long_b));
        assert_eq!(name_a.chars().count(), 64);
        assert_eq!(name_b.chars().count(), 64);
        assert!(valid_profile_name(&name_a));
        assert!(valid_profile_name(&name_b));
        assert_ne!(name_a, name_b);
        assert_eq!(default_profile_name(Some("  \t\n ")), "default");
        assert_eq!(default_profile_name(None), "default");
        assert_eq!(
            default_profile_name(Some("a\nb\rc@example.test")),
            "abc@example.test"
        );
    }

    #[test]
    fn host_entry_uses_multi_profile_schema_only() {
        let mut st = sample();
        let host = st.hosts["https://git.acme.test"].profiles["default"].clone();
        let entry = HostEntry {
            active: Some("work".into()),
            profiles: BTreeMap::from([(
                "work".into(),
                Host {
                    refresh_token: Some("MARKER_REFRESH".into()),
                    client_secret: Some("MARKER_SECRET".into()),
                    email: Some("alice@acme.test".into()),
                    ..host.clone()
                },
            )]),
        };
        st.hosts.insert("https://git.acme.test".into(), entry);
        let value = serde_json::to_value(&st).unwrap();
        let serialized_entry = value["hosts"]["https://git.acme.test"].as_object().unwrap();
        assert_eq!(serialized_entry.len(), 2);
        assert!(serialized_entry.contains_key("active"));
        assert!(serialized_entry.contains_key("profiles"));
        assert!(!serialized_entry.contains_key("id_token"));
        assert!(!serialized_entry.contains_key("refresh_token"));
        assert!(!serialized_entry.contains_key("client_secret"));

        let legacy_flat = serde_json::json!({
            "hosts": {
                "https://git.acme.test": host
            }
        });
        assert!(serde_json::from_value::<Store>(legacy_flat).is_err());
    }

    #[test]
    fn origin_gitconfig_filenames_are_deterministic_safe_and_collision_free() {
        let origins = [
            "https://git.gitfacet.com",
            "https://git.acme.test",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
            "http://a:80",
            "http://a",
            "https://a",
            "https://a:8443",
            "https://a-8443",
            "http://1:8080",
            "https://git.acme.test:8443",
            "https://../etc/passwd",
            "https://a..b.test",
            "https://with space.test",
            "..",
            "",
        ];
        let mut seen = std::collections::BTreeSet::new();
        for o in origins {
            let name = origin_gitconfig_filename(o);
            assert_eq!(name, origin_gitconfig_filename(o), "deterministic for {o}");
            assert!(name.ends_with(".gitconfig"), "{name}");
            assert!(!name.contains('/'), "{name}");
            assert!(!name.contains('\\'), "{name}");
            assert!(!name.contains(".."), "{name}");
            assert!(!name.chars().any(char::is_whitespace), "{name}");
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-'),
                "{name}"
            );
            assert!(name.len() <= 91, "{name}");
            assert!(seen.insert(name.clone()), "collision for {o}: {name}");
        }

        // Very long hostnames stay bounded and still distinct.
        let long_a = format!("https://{}.acme.test", "a".repeat(200));
        let long_b = format!("https://{}.acme.test", "a".repeat(199));
        let name_a = origin_gitconfig_filename(&long_a);
        let name_b = origin_gitconfig_filename(&long_b);
        assert!(name_a.len() <= 91, "{name_a}");
        assert!(name_b.len() <= 91, "{name_b}");
        assert_ne!(name_a, name_b);
    }
}
