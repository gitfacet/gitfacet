//! Resource limits (SEC-04, SEC-05, SEC-12, SEC-15) behind a small interface: each limit
//! receives a key (workspace then identity, SEC-10). Native facet storage has its own bounded
//! maintenance and disk controls.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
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
    /// Maximum inactivity on an upstream call (`GITACL_UPSTREAM_TIMEOUT_SECS`).
    pub upstream_timeout_secs: u64,
    /// Pushes accepted per identity per minute (`GITACL_PUSHES_PER_MINUTE`).
    pub pushes_per_minute: usize,
    /// Maximum time a push may wait for its repository write lock.
    pub push_queue_secs: u64,
    /// Branch creations per credential and rolling hour. `None` keeps the development
    /// identity unlimited when the variable is absent. Production defaults to ten in the
    /// handler, while an explicit variable is always represented here.
    pub branch_creates_per_hour: Option<usize>,
    /// Tags at most in one upstream repository (`GITACL_MAX_TAGS`). Above it no tag is served
    /// and none can be created.
    pub max_tags: usize,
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
            branch_creates_per_hour: None,
            max_tags: 5000,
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
            branch_creates_per_hour: match var("GITACL_BRANCH_CREATES_PER_HOUR") {
                None => None,
                Some(v) => Some(
                    v.trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .with_context(|| {
                            "invalid GITACL_BRANCH_CREATES_PER_HOUR: positive integer expected"
                        })?,
                ),
            },
            max_tags: num("GITACL_MAX_TAGS", d.max_tags as u64)? as usize,
        })
    }
}

/// Maximum identities tracked by the rate limiter.
const RATE_KEYS: usize = 4096;
const RATE_WINDOW: Duration = Duration::from_secs(60);
/// `Retry-After` (seconds) of a push refused because every push permit is taken: about the
/// time a one-commit push takes once the upstream answers normally.
pub const PUSH_RETRY_AFTER_SECS: u64 = 1;

pub struct Limits {
    pub cfg: LimitsConfig,
    /// Per-repository admission pools. Entries are bounded and idle pools are evicted so a
    /// hosted gateway cannot retain a semaphore for every repository ever seen.
    pushes: Mutex<HashMap<String, Arc<Semaphore>>>,
    rate: Mutex<HashMap<String, VecDeque<Instant>>>,
}

/// A push permit owns one permit from the repository-specific pool.
pub struct PushPermit {
    _repo: OwnedSemaphorePermit,
}

impl Limits {
    pub fn new(cfg: LimitsConfig) -> Self {
        Limits {
            cfg,
            pushes: Mutex::new(HashMap::new()),
            rate: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn try_push(&self) -> Option<PushPermit> {
        self.try_push_for_repo("default\u{0}depot")
    }

    /// Non-blocking permit scoped to one repository. A saturated repository cannot affect any
    /// other key.
    pub fn try_push_for_repo(&self, key: &str) -> Option<PushPermit> {
        let mut pools = self.pushes.lock().unwrap();
        if pools.len() >= 1024 && !pools.contains_key(key) {
            pools.retain(|_, pool| pool.available_permits() < self.cfg.max_concurrent_pushes);
            if pools.len() >= 1024 {
                // Every retained pool has an active permit. Do not evict one and create a
                // second pool for the same key, which would break the per-repository bound.
                return None;
            }
        }
        let semaphore = pools
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(self.cfg.max_concurrent_pushes)))
            .clone();
        // Acquire inside the map lock so `retain` cannot evict this pool between lookup and
        // permit acquisition.
        let repo = semaphore.try_acquire_owned().ok()?;
        Some(PushPermit { _repo: repo })
    }

    /// Push permits currently free.
    pub fn available_pushes(&self) -> usize {
        let pools = self.pushes.lock().unwrap();
        if let Some(available) = pools.values().map(|pool| pool.available_permits()).min() {
            available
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
        assert_eq!(d.branch_creates_per_hour, None);
        let c =
            LimitsConfig::from_lookup(|n| (n == "GITACL_PUSHES_PER_MINUTE").then(|| "3".into()))
                .unwrap();
        assert_eq!(c.pushes_per_minute, 3);
        assert!(LimitsConfig::from_lookup(|_| Some("0".into())).is_err());
        assert!(LimitsConfig::from_lookup(|_| Some("x".into())).is_err());
        let c = LimitsConfig::from_lookup(|n| {
            (n == "GITACL_BRANCH_CREATES_PER_HOUR").then(|| "7".into())
        })
        .unwrap();
        assert_eq!(c.branch_creates_per_hour, Some(7));
        assert_eq!(d.max_tags, 5000);
        let c = LimitsConfig::from_lookup(|n| (n == "GITACL_MAX_TAGS").then(|| "12".into()));
        assert_eq!(c.unwrap().max_tags, 12);
        assert!(
            LimitsConfig::from_lookup(|n| (n == "GITACL_MAX_TAGS").then(|| "0".into())).is_err()
        );
        assert!(LimitsConfig::from_lookup(|n| {
            (n == "GITACL_BRANCH_CREATES_PER_HOUR").then(|| "0".into())
        })
        .is_err());
    }

    #[test]
    fn push_semaphore() {
        let l = Limits::new(LimitsConfig::default());
        let permits: Vec<_> = (0..8).map(|_| l.try_push().unwrap()).collect();
        assert!(l.try_push().is_none());
        drop(permits);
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

    #[test]
    fn eviction_retains_active_pool_and_refuses_overflow() {
        let l = Limits::new(LimitsConfig {
            max_concurrent_pushes: 2,
            ..Default::default()
        });
        let held = l.try_push_for_repo("target\0repo").unwrap();
        for i in 0..1023 {
            assert!(l.try_push_for_repo(&format!("idle-{i}\0repo")).is_some());
        }
        // 1024 pools exist (1 active + 1023 idle); adding another evicts only idle pools.
        assert!(l.try_push_for_repo("new\0repo").is_some());
        let second = l.try_push_for_repo("target\0repo").unwrap();
        assert!(l.try_push_for_repo("target\0repo").is_none());
        drop((held, second));

        // When all 1024 pools hold active permits, a 1025th repository is refused.
        let busy = Limits::new(LimitsConfig {
            max_concurrent_pushes: 1,
            ..Default::default()
        });
        let mut active = Vec::new();
        for i in 0..1024 {
            active.push(busy.try_push_for_repo(&format!("busy-{i}\0repo")).unwrap());
        }
        assert!(busy.try_push_for_repo("overflow\0repo").is_none());
        drop(active);
    }
}
