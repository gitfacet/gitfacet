//! Gateway configuration from environment variables.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use gitacl_core::{current_uid, private_dir};

use crate::limits::LimitsConfig;

/// Default maximum file size: 100 MiB.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 104_857_600;
/// Default maximum push size: 256 MiB (SEC-04).
pub const DEFAULT_MAX_PUSH_BYTES: u64 = 268_435_456;
/// Default maximum drain on shutdown: 30 s.
pub const DEFAULT_DRAIN_SECS: u64 = 30;
/// Maximum graceful drain duration supported by the deployment.
pub const MAX_DRAIN_SECS: u64 = 30;
/// Default interval of the keepalive packets sent while a push is processed: 5 s, the default
/// of Git's own `receive.keepAlive` (#85).
pub const DEFAULT_PUSH_KEEPALIVE_SECS: u64 = 5;
/// Maximum interval that preserves the load-robustness guarantee with two seconds of scheduling
/// margin before the 10 s silence bound.
pub const MAX_PUSH_KEEPALIVE_SECS: u64 = 8;

#[derive(Debug, Clone)]
pub struct GatewayConfig {
    /// `GITACL_LISTEN`, else `0.0.0.0:$PORT`, else `0.0.0.0:8080`.
    pub listen: SocketAddr,
    /// `GITACL_STATE_DIR`: private directory (temporary push repos, rule clones).
    pub state_dir: PathBuf,
    /// Native facet cache directory (`GITACL_CACHE_DIR`, or the state directory when omitted).
    pub cache_dir: PathBuf,
    /// Upstream base URL used by the native policy store.
    pub upstream_url: String,
    /// Maximum number of branches advertised for one repository.
    pub max_branches: usize,
    /// Native readiness and freshness bounds.
    pub ready_check: std::time::Duration,
    pub rules_fail: std::time::Duration,
    pub head_check: std::time::Duration,
    /// `PUBLIC_URL`: public origin, without trailing `/`. Sole source of the URL advertised
    /// by discovery (never derived from the `Host` header, SEC-13).
    pub public_url: Option<String>,
    /// `GITACL_MAX_FILE_BYTES` (default 100 MiB, GitHub limit).
    pub max_file_bytes: u64,
    /// `GITACL_MAX_PUSH_BYTES` (default 256 MiB).
    pub max_push_bytes: u64,
    /// Resource limits (concurrent pushes, connections, timeouts, rate limit).
    pub limits: LimitsConfig,
    /// `GITACL_DRAIN_SECS` (default 30): on SIGTERM or SIGINT, the gateway stops accepting
    /// connections and lets requests in flight finish for at most this long, then exits.
    /// The host's delay before a forced stop must be at least as long.
    pub drain_secs: u64,
    /// `GITACL_PUSH_KEEPALIVE_SECS` (default 5, 0 disables, at most 8): once a push body is
    /// received, a client that negotiated `side-band-64k` gets Git's keepalive packet after
    /// this many seconds without data, and then at that interval, until the push result (#85).
    pub push_keepalive_secs: u64,
}

impl GatewayConfig {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Configuration from an environment lookup function (tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |name: &str| get(name).filter(|v| !v.is_empty());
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
                    _ => bail!("invalid {name}: {v:?} (positive byte count expected)"),
                },
            }
        };
        Ok(GatewayConfig {
            listen: listen
                .parse()
                .with_context(|| format!("invalid listen address: {listen:?}"))?,
            state_dir: var("GITACL_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("git-acl")),
            cache_dir: var("GITACL_CACHE_DIR")
                .or_else(|| var("GITACL_STATE_DIR"))
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("git-acl")),
            upstream_url: var("GITACL_UPSTREAM_URL")
                .unwrap_or_else(|| "https://github.com".to_string())
                .trim()
                .trim_end_matches('/')
                .to_string(),
            max_branches: match var("GITACL_MAX_BRANCHES") {
                None => 1000,
                Some(value) => value
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|value| *value > 0)
                    .ok_or_else(|| anyhow::anyhow!("invalid GITACL_MAX_BRANCHES: {value:?}"))?,
            },
            ready_check: duration_secs(var, "GITACL_READY_CHECK_SECS", 5)?,
            rules_fail: duration_secs(var, "GITACL_RULES_FAIL_SECS", 30)?,
            head_check: duration_secs(var, "GITACL_HEAD_CHECK_SECS", 30)?,
            public_url: var("PUBLIC_URL").map(|u| u.trim().trim_end_matches('/').to_string()),
            max_file_bytes: bytes("GITACL_MAX_FILE_BYTES", DEFAULT_MAX_FILE_BYTES)?,
            max_push_bytes: bytes("GITACL_MAX_PUSH_BYTES", DEFAULT_MAX_PUSH_BYTES)?,
            limits: LimitsConfig::from_lookup(var)?,
            drain_secs: match var("GITACL_DRAIN_SECS") {
                None => DEFAULT_DRAIN_SECS,
                Some(v) => match v.trim().parse::<u64>() {
                    Ok(n) if (1..=MAX_DRAIN_SECS).contains(&n) => n,
                    _ => bail!(
                        "invalid GITACL_DRAIN_SECS: {v:?} (1 to {MAX_DRAIN_SECS} seconds expected)"
                    ),
                },
            },
            push_keepalive_secs: match var("GITACL_PUSH_KEEPALIVE_SECS") {
                None => DEFAULT_PUSH_KEEPALIVE_SECS,
                Some(v) => match v.trim().parse::<u64>() {
                    Ok(n) if n <= MAX_PUSH_KEEPALIVE_SECS => n,
                    _ => bail!(
                        "invalid GITACL_PUSH_KEEPALIVE_SECS: {v:?} (0 to {MAX_PUSH_KEEPALIVE_SECS} seconds expected, 0 disables)"
                    ),
                },
            },
        })
    }

    /// Interval of the push keepalive packets, `None` when disabled (`0`).
    pub fn push_keepalive(&self) -> Option<std::time::Duration> {
        (self.push_keepalive_secs > 0)
            .then(|| std::time::Duration::from_secs(self.push_keepalive_secs))
    }

    /// Private state directory (SEC-20): created or tightened to 0700, refused if it is a
    /// symlink or owned by another user. Leftovers from interrupted pushes (`pushes/`) are
    /// removed (SEC-05). Called by [`crate::serve`].
    pub fn prepare_state_dir(&self) -> Result<()> {
        private_dir(&self.state_dir)?;
        prepare_cache_dir(&self.cache_dir)?;
        let pushes = self.state_dir.join("pushes");
        if let Ok(meta) = std::fs::symlink_metadata(&pushes) {
            if meta.file_type().is_symlink() {
                bail!("{} is a symlink: refused", pushes.display());
            }
            let r = if meta.is_dir() {
                std::fs::remove_dir_all(&pushes)
            } else {
                std::fs::remove_file(&pushes)
            };
            r.with_context(|| format!("cleaning {}", pushes.display()))?;
        }
        private_dir(&pushes)?;
        let uploads = self.state_dir.join("uploads");
        if let Ok(meta) = std::fs::symlink_metadata(&uploads) {
            if meta.file_type().is_symlink() {
                bail!("{} is a symlink: refused", uploads.display());
            }
            let r = if meta.is_dir() {
                std::fs::remove_dir_all(&uploads)
            } else {
                std::fs::remove_file(&uploads)
            };
            r.with_context(|| format!("cleaning {}", uploads.display()))?;
        }
        private_dir(&uploads)
    }
}

fn prepare_cache_dir(cache_dir: &Path) -> Result<()> {
    prepare_cache_dir_for_uid(cache_dir, current_uid())
}

fn prepare_cache_dir_for_uid(cache_dir: &Path, me: u32) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(cache_dir) {
        Err(_) => private_dir(cache_dir)?,
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!("{} is a symlink: refused", cache_dir.display());
            }
            if !meta.is_dir() {
                bail!("{} is not a directory", cache_dir.display());
            }
            // Bind-mounted container cache roots (e.g. `-v /host:/cache` into UID 2001) keep the
            // mountpoint's UID, while all tenant/repo/staging subdirectories created inside it
            // remain strictly UID-owned 0700.
            if meta.uid() == me {
                private_dir(cache_dir)?;
            }
        }
    }
    private_dir(&cache_dir.join("staging"))
}

fn duration_secs(
    var: impl Fn(&str) -> Option<String>,
    name: &str,
    default: u64,
) -> Result<std::time::Duration> {
    match var(name) {
        None => Ok(std::time::Duration::from_secs(default)),
        Some(value) => value
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0)
            .map(std::time::Duration::from_secs)
            .ok_or_else(|| {
                anyhow::anyhow!("invalid {name}: {value:?} (positive seconds expected)")
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(vars: &[(&str, &str)]) -> Result<GatewayConfig> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        GatewayConfig::from_lookup(|n| vars.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone()))
    }

    #[test]
    fn listen_address_falls_back_to_port() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.listen.to_string(), "0.0.0.0:8080");
        let c = cfg(&[("PORT", "4321")]).unwrap();
        assert_eq!(c.listen.to_string(), "0.0.0.0:4321");
        let c = cfg(&[("PORT", "4321"), ("GITACL_LISTEN", "127.0.0.1:9")]).unwrap();
        assert_eq!(c.listen.to_string(), "127.0.0.1:9");
        assert!(cfg(&[("PORT", "x")]).is_err());
    }

    #[test]
    fn public_url_without_trailing_slash() {
        let c = cfg(&[("PUBLIC_URL", " https://git.acme.test/ ")]).unwrap();
        assert_eq!(c.public_url.as_deref(), Some("https://git.acme.test"));
        assert_eq!(cfg(&[]).unwrap().public_url, None);
    }

    #[test]
    fn native_engine_settings_have_safe_defaults_and_trim_urls() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.upstream_url, "https://github.com");
        assert_eq!(c.max_branches, 1000);
        assert_eq!(c.ready_check, std::time::Duration::from_secs(5));
        assert_eq!(c.rules_fail, std::time::Duration::from_secs(30));
        assert_eq!(c.head_check, std::time::Duration::from_secs(30));
        let c = cfg(&[
            ("GITACL_CACHE_DIR", "/tmp/cache"),
            ("GITACL_UPSTREAM_URL", " https://git.example/ "),
            ("GITACL_MAX_BRANCHES", "12"),
            ("GITACL_READY_CHECK_SECS", "2"),
            ("GITACL_RULES_FAIL_SECS", "9"),
            ("GITACL_HEAD_CHECK_SECS", "4"),
        ])
        .unwrap();
        assert_eq!(c.cache_dir, PathBuf::from("/tmp/cache"));
        assert_eq!(c.upstream_url, "https://git.example");
        assert_eq!(c.max_branches, 12);
        assert_eq!(c.ready_check, std::time::Duration::from_secs(2));
        assert_eq!(c.rules_fail, std::time::Duration::from_secs(9));
        assert_eq!(c.head_check, std::time::Duration::from_secs(4));
        assert!(cfg(&[("GITACL_MAX_BRANCHES", "0")]).is_err());
        assert!(cfg(&[("GITACL_READY_CHECK_SECS", "0")]).is_err());
    }

    #[test]
    fn size_limits() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.max_file_bytes, DEFAULT_MAX_FILE_BYTES);
        assert_eq!(c.max_push_bytes, DEFAULT_MAX_PUSH_BYTES);
        let c = cfg(&[
            ("GITACL_MAX_FILE_BYTES", "1048576"),
            ("GITACL_MAX_PUSH_BYTES", "4096"),
        ])
        .unwrap();
        assert_eq!((c.max_file_bytes, c.max_push_bytes), (1_048_576, 4096));
        assert!(cfg(&[("GITACL_MAX_FILE_BYTES", "-1")]).is_err());
        assert!(cfg(&[("GITACL_MAX_PUSH_BYTES", "0")]).is_err());
        assert!(cfg(&[("GITACL_PUSHES_PER_MINUTE", "0")]).is_err());
    }

    #[test]
    fn push_keepalive_interval() {
        let d = cfg(&[]).unwrap();
        assert_eq!(d.push_keepalive_secs, DEFAULT_PUSH_KEEPALIVE_SECS);
        assert_eq!(d.push_keepalive(), Some(std::time::Duration::from_secs(5)));
        let off = cfg(&[("GITACL_PUSH_KEEPALIVE_SECS", "0")]).unwrap();
        assert_eq!(off.push_keepalive(), None);
        let c = cfg(&[("GITACL_PUSH_KEEPALIVE_SECS", "8")]).unwrap();
        assert_eq!(
            c.push_keepalive(),
            Some(std::time::Duration::from_secs(MAX_PUSH_KEEPALIVE_SECS))
        );
        for bad in ["-1", "9", "10", "3600", "five", "1.5"] {
            assert!(
                cfg(&[("GITACL_PUSH_KEEPALIVE_SECS", bad)]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn drain_duration() {
        assert_eq!(cfg(&[]).unwrap().drain_secs, DEFAULT_DRAIN_SECS);
        assert_eq!(cfg(&[("GITACL_DRAIN_SECS", "30")]).unwrap().drain_secs, 30);
        for bad in ["0", "-1", "x", "31", "3600"] {
            assert!(cfg(&[("GITACL_DRAIN_SECS", bad)]).is_err(), "{bad}");
        }
    }

    #[test]
    fn state_dir_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("git-acl-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut c = cfg(&[]).unwrap();
        c.state_dir = root.join("s");
        c.cache_dir = root.join("c");
        c.prepare_state_dir().unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&c.state_dir), 0o700);
        assert_eq!(mode(&c.cache_dir), 0o700);
        assert_eq!(mode(&c.cache_dir.join("staging")), 0o700);
        // Leftovers from an interrupted push: removed at startup.
        std::fs::create_dir_all(c.state_dir.join("pushes/123-0-1/objects")).unwrap();
        c.prepare_state_dir().unwrap();
        assert_eq!(
            std::fs::read_dir(c.state_dir.join("pushes"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(mode(&c.state_dir.join("pushes")), 0o700);
        std::fs::create_dir_all(c.state_dir.join("uploads/123-0-1/objects")).unwrap();
        c.prepare_state_dir().unwrap();
        assert_eq!(
            std::fs::read_dir(c.state_dir.join("uploads"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(mode(&c.state_dir.join("uploads")), 0o700);
        // Overly permissive mode: tightened to 0700.
        std::fs::set_permissions(&c.state_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        c.prepare_state_dir().unwrap();
        assert_eq!(mode(&c.state_dir), 0o700);
        // Symlink: refused.
        std::os::unix::fs::symlink(&c.state_dir, root.join("link")).unwrap();
        c.state_dir = root.join("link");
        assert!(c.prepare_state_dir().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_dir_supports_foreign_mountpoint_with_private_staging_and_refuses_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("git-acl-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        // Owned cache_dir is tightened to 0700 and creates a 0700 staging directory.
        let owned = root.join("owned");
        std::fs::create_dir_all(&owned).unwrap();
        std::fs::set_permissions(&owned, std::fs::Permissions::from_mode(0o755)).unwrap();
        prepare_cache_dir(&owned).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&owned), 0o700);
        assert_eq!(mode(&owned.join("staging")), 0o700);

        // Foreign mountpoint UID succeeds when writable and keeps staging 0700 owned by current UID.
        let foreign = root.join("foreign");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o777)).unwrap();
        let other_uid = current_uid().wrapping_add(1);
        prepare_cache_dir_for_uid(&foreign, other_uid).unwrap();
        assert_eq!(mode(&foreign), 0o777);
        assert_eq!(mode(&foreign.join("staging")), 0o700);

        // Symlink cache_dir is always refused, even under a foreign UID.
        let link = root.join("link");
        std::os::unix::fs::symlink(&owned, &link).unwrap();
        assert!(prepare_cache_dir(&link).is_err());
        assert!(prepare_cache_dir_for_uid(&link, other_uid).is_err());

        // Non-directory cache_dir is refused.
        let file = root.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(prepare_cache_dir(&file).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
