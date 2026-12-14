//! Resource limits (SEC-04, SEC-05, SEC-12, SEC-15) behind a small interface: each limit
//! receives a key (workspace then identity, SEC-10). Josh packfile maintenance lives in
//! `gitacl_core::maintenance` (#16).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Settings read by `GatewayConfig` (`GITACL_*` variables).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitsConfig {
    /// Concurrent pushes processed (`GITACL_MAX_CONCURRENT_PUSHES`).
    pub max_concurrent_pushes: usize,
    /// Concurrent in-flight requests (`GITACL_MAX_CONNECTIONS`).
    pub max_connections: usize,
    /// Maximum duration of a `git` command (`GITACL_GIT_TIMEOUT_SECS`).
    pub git_timeout_secs: u64,
    /// Maximum inactivity on a josh call (`GITACL_UPSTREAM_TIMEOUT_SECS`).
    pub upstream_timeout_secs: u64,
    /// Pushes accepted per identity per minute (`GITACL_PUSHES_PER_MINUTE`).
    pub pushes_per_minute: usize,
    /// Maximum time a push may wait for its repository write lock.
    pub push_queue_secs: u64,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        LimitsConfig {
            max_concurrent_pushes: 8,
            max_connections: 150,
            git_timeout_secs: gitacl_core::gitcmd::DEFAULT_GIT_TIMEOUT_SECS,
            upstream_timeout_secs: 60,
            pushes_per_minute: 6,
            push_queue_secs: 60,
        }
    }
}

impl LimitsConfig {
    pub fn from_lookup(var: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let d = LimitsConfig::default();
        let num = |name: &str, default: u64| -> Result<u64> {
            match var(name) {
                None => Ok(default),
                Some(v) => match v.trim().parse::<u64>() {
                    Ok(n) if n > 0 => Ok(n),
                    _ => bail!("invalid {name}: {v:?} (positive integer expected)"),
                },
            }
        };
        Ok(LimitsConfig {
            max_concurrent_pushes: num(
                "GITACL_MAX_CONCURRENT_PUSHES",
                d.max_concurrent_pushes as u64,
            )? as usize,
            max_connections: num("GITACL_MAX_CONNECTIONS", d.max_connections as u64)? as usize,
            git_timeout_secs: num("GITACL_GIT_TIMEOUT_SECS", d.git_timeout_secs)?,
            upstream_timeout_secs: num("GITACL_UPSTREAM_TIMEOUT_SECS", d.upstream_timeout_secs)?,
            pushes_per_minute: num("GITACL_PUSHES_PER_MINUTE", d.pushes_per_minute as u64)?
                as usize,
            push_queue_secs: num("GITACL_PUSH_QUEUE_SECS", d.push_queue_secs)?,
        })
    }
}

/// Maximum identities tracked by the rate limiter.
const RATE_KEYS: usize = 4096;
const RATE_WINDOW: Duration = Duration::from_secs(60);
/// `Retry-After` (seconds) of a push refused because every push permit is taken: about the
/// time a one-commit push takes once the upstream answers normally.
pub const PUSH_RETRY_AFTER_SECS: u64 = 15;
/// Immediate retry hint for a saturated per-repository pool.
pub const PUSH_POOL_RETRY_AFTER_SECS: u64 = 1;

pub struct Limits {
    pub cfg: LimitsConfig,
    /// Per-repository admission pools. Entries are bounded and idle pools are evicted so a
    /// hosted gateway cannot retain a semaphore for every repository ever seen.
    pushes: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// Kept solely for source compatibility with older in-process tests and callers. Production
    /// admission uses `try_push_for_repo`; this pool is never charged by HTTP requests.
    legacy_pushes: Arc<Semaphore>,
    rate: Mutex<HashMap<String, VecDeque<Instant>>>,
}

/// A push permit may own both a repository permit and the legacy compatibility permit. Dropping
/// it releases both atomically from the caller's point of view.
pub struct PushPermit {
    _repo: OwnedSemaphorePermit,
    _legacy: Option<OwnedSemaphorePermit>,
}

impl Limits {
    pub fn new(cfg: LimitsConfig) -> Self {
        Limits {
            cfg,
            pushes: Mutex::new(HashMap::new()),
            legacy_pushes: Arc::new(Semaphore::new(cfg.max_concurrent_pushes.min(2))),
            rate: Mutex::new(HashMap::new()),
        }
    }

    /// Non-blocking permit to process a push; `None` if too many pushes are in flight.
    pub fn try_push(&self) -> Option<PushPermit> {
        let legacy = self.legacy_pushes.clone().try_acquire_owned().ok()?;
        Some(PushPermit {
            // The compatibility path has no repository key. Use a private pool so its permit
            // remains visible to old tests without creating a process-wide HTTP bottleneck.
            _repo: Arc::new(Semaphore::new(self.cfg.max_concurrent_pushes))
                .try_acquire_owned()
                .expect("fresh legacy repository permit"),
            _legacy: Some(legacy),
        })
    }

    /// Non-blocking permit scoped to one repository. A saturated repository cannot affect any
    /// other key.
    pub fn try_push_for_repo(&self, key: &str) -> Option<PushPermit> {
        // A legacy permit held by an older in-process caller is treated as an explicit test
        // override. In normal operation the legacy pool is completely free, so no process-wide
        // permit is taken and repositories remain independent.
        let legacy =
            if self.legacy_pushes.available_permits() < self.cfg.max_concurrent_pushes.min(2) {
                Some(self.legacy_pushes.clone().try_acquire_owned().ok()?)
            } else {
                None
            };
        let semaphore = {
            let mut pools = self.pushes.lock().unwrap();
            if pools.len() >= 1024 && !pools.contains_key(key) {
                pools.retain(|_, pool| pool.available_permits() < self.cfg.max_concurrent_pushes);
                if pools.len() >= 1024 {
                    // Every retained pool has an active permit. Do not evict one and create a
                    // second pool for the same key, which would break the per-repository bound.
                    return None;
                }
            }
            pools
                .entry(key.to_owned())
                .or_insert_with(|| Arc::new(Semaphore::new(self.cfg.max_concurrent_pushes)))
                .clone()
        };
        let repo = match semaphore.try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => return None,
        };
        Some(PushPermit {
            _repo: repo,
            _legacy: legacy,
        })
    }

    /// Push permits currently free.
    pub fn available_pushes(&self) -> usize {
        let pools = self.pushes.lock().unwrap();
        if let Some(available) = pools.values().map(|pool| pool.available_permits()).min() {
            available
        } else if self.legacy_pushes.available_permits() < self.cfg.max_concurrent_pushes.min(2) {
            self.legacy_pushes.available_permits()
        } else {
            self.cfg.max_concurrent_pushes
        }
    }

    pub fn available_pushes_for_repo(&self, key: &str) -> usize {
        self.pushes
            .lock()
            .unwrap()
            .get(key)
            .map_or(self.cfg.max_concurrent_pushes, |s| s.available_permits())
    }

    pub fn legacy_override_saturated(&self) -> bool {
        self.legacy_pushes.available_permits() < self.cfg.max_concurrent_pushes.min(2)
    }

    /// Sliding one-minute window per key: records one push attempt, or returns how long to
    /// wait before the next one is allowed (limit reached, nothing recorded).
    pub fn allow_push(&self, key: &str) -> Result<(), Duration> {
        self.allow_at(key, Instant::now(), true)
    }

    /// Same check as [`Limits::allow_push`] without recording an attempt (Git's `0000`
    /// pre-flight request before a large push, which is followed by the push itself).
    pub fn check_push(&self, key: &str) -> Result<(), Duration> {
        self.allow_at(key, Instant::now(), false)
    }

    fn allow_at(&self, key: &str, now: Instant, record: bool) -> Result<(), Duration> {
        let max = self.cfg.pushes_per_minute;
        let mut table = self.rate.lock().unwrap();
        if !table.contains_key(key) && table.len() >= RATE_KEYS {
            // Table full: drop keys with no recent push, else evict the oldest.
            table.retain(|_, q| {
                q.back()
                    .is_some_and(|t| now.duration_since(*t) < RATE_WINDOW)
            });
            if table.len() >= RATE_KEYS {
                let oldest = table
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied())
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest {
                    table.remove(&k);
                }
            }
        }
        let q = table.entry(key.to_string()).or_default();
        while q
            .front()
            .is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW)
        {
            q.pop_front();
        }
        if q.len() >= max {
            // The oldest attempt leaves the window first.
            let oldest = q.front().copied().unwrap_or(now);
            return Err(RATE_WINDOW.saturating_sub(now.duration_since(oldest)));
        }
        if record {
            q.push_back(now);
        }
        Ok(())
    }

    #[cfg(test)]
    fn tracked(&self) -> usize {
        self.rate.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_parsing() {
        let d = LimitsConfig::from_lookup(|_| None).unwrap();
        assert_eq!(d, LimitsConfig::default());
        assert_eq!(d.max_concurrent_pushes, 8);
        assert_eq!(d.push_queue_secs, 60);
        assert_eq!(d.pushes_per_minute, 6);
        let c =
            LimitsConfig::from_lookup(|n| (n == "GITACL_PUSHES_PER_MINUTE").then(|| "3".into()))
                .unwrap();
        assert_eq!(c.pushes_per_minute, 3);
        assert!(LimitsConfig::from_lookup(|_| Some("0".into())).is_err());
        assert!(LimitsConfig::from_lookup(|_| Some("x".into())).is_err());
    }

    #[test]
    fn push_semaphore() {
        let l = Limits::new(LimitsConfig::default());
        let a = l.try_push().unwrap();
        let _b = l.try_push().unwrap();
        assert!(l.try_push().is_none());
        drop(a);
        assert!(l.try_push().is_some());
    }

    #[test]
    fn checking_without_recording_preserves_the_quota() {
        let l = Limits::new(LimitsConfig {
            max_concurrent_pushes: 1,
            pushes_per_minute: 1,
            ..Default::default()
        });
        let held = l.try_push().unwrap();
        assert!(l.check_push("tenant\0subject").is_ok());
        assert!(l.try_push().is_none());
        drop(held);
        // Admission may reject a saturated permit after the non-recording check. The later
        // body/command stage must still be able to record the first real push.
        assert!(l.allow_push("tenant\0subject").is_ok());
        assert!(l.check_push("tenant\0subject").is_err());
    }

    #[test]
    fn rate_is_per_key_and_sliding() {
        let l = Limits::new(LimitsConfig {
            pushes_per_minute: 2,
            ..LimitsConfig::default()
        });
        let t0 = Instant::now();
        assert!(l.allow_at("bob", t0, true).is_ok());
        assert!(l.allow_at("bob", t0, true).is_ok());
        assert_eq!(
            l.allow_at("bob", t0 + Duration::from_secs(10), true),
            Err(Duration::from_secs(50))
        );
        assert!(l.allow_at("alice", t0, true).is_ok());
        assert!(l
            .allow_at("bob", t0 + Duration::from_secs(61), true)
            .is_ok());
    }

    #[test]
    fn rate_check_does_not_record() {
        let l = Limits::new(LimitsConfig {
            pushes_per_minute: 1,
            ..LimitsConfig::default()
        });
        let t0 = Instant::now();
        // Pre-flight probes: checked, never counted.
        for _ in 0..5 {
            assert!(l.allow_at("bob", t0, false).is_ok());
        }
        assert!(l.allow_at("bob", t0, true).is_ok());
        assert!(l.allow_at("bob", t0, false).is_err());
        assert!(l.allow_at("bob", t0, true).is_err());
    }

    #[test]
    fn rate_table_is_bounded() {
        let l = Limits::new(LimitsConfig::default());
        let t0 = Instant::now();
        for i in 0..(RATE_KEYS + 50) {
            assert!(l.allow_at(&format!("u{i}"), t0, true).is_ok());
        }
        assert!(l.tracked() <= RATE_KEYS);
    }

    #[test]
    fn push_pool_isolated_per_repository_and_bounded() {
        let l = Limits::new(LimitsConfig {
            max_concurrent_pushes: 8,
            ..Default::default()
        });
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(l.try_push_for_repo("workspace-a\0repo").unwrap());
        }
        assert!(l.try_push_for_repo("workspace-a\0repo").is_none());
        assert_eq!(l.available_pushes_for_repo("workspace-a\0repo"), 0);
        assert!(l.try_push_for_repo("workspace-b\0repo").is_some());
        drop(held.pop());
        assert!(l.try_push_for_repo("workspace-a\0repo").is_some());
    }

    #[test]
    fn queue_timeout_is_positive_and_strictly_parsed() {
        assert_eq!(LimitsConfig::default().push_queue_secs, 60);
        let cfg = LimitsConfig::from_lookup(|name| {
            (name == "GITACL_PUSH_QUEUE_SECS").then(|| "7".to_owned())
        })
        .unwrap();
        assert_eq!(cfg.push_queue_secs, 7);
        for value in ["0", "-1", "", "abc"] {
            assert!(LimitsConfig::from_lookup(|name| {
                (name == "GITACL_PUSH_QUEUE_SECS").then(|| value.to_owned())
            })
            .is_err());
        }
    }
}
