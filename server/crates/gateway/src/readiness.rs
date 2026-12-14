//! `/ready` answered from memory (#81).
//!
//! The readiness check used to read the branch tip through josh-proxy while holding a lock, so
//! under push saturation it waited behind josh-proxy's queue and stayed silent for minutes.
//! Now the network checks (identity provider, tenant resolver, josh lease and hardening, tip,
//! rules at the tip) run in a background **refresh**, one at a time, and the probe answers from
//! the last refresh and from what requests observed:
//!
//! - josh-proxy hardened and usable: checked on every probe, locally (no network);
//! - last refresh successful, and a successful read of the tip (by the refresh or by a request)
//!   less than [`READY_MAX_AGE`] ago;
//! - rules at the tip last seen by requests not known to be invalid (in-memory rules cache).
//!
//! A probe never performs a network call. It starts a refresh when the last one is older than
//! [`READY_TTL`], failed, or describes another tip than the one requests see; it then waits for
//! that refresh at most [`READY_WAIT`] when a recent success is known (so the answer stays under
//! one second whatever josh-proxy is doing), or [`READY_WAIT_UNKNOWN`] when nothing good is
//! known yet (cold start, outage, invalid rules: the answer would otherwise be 503 while the
//! service may already have recovered).
//!
//! Without a fixed repository (multi-tenant), no tip read by requests can confirm that the
//! service still works, and the control plane is the dependency to watch: every probe then
//! waits for a refresh (shared by concurrent probes), at most [`READY_WAIT_UNKNOWN`], and a
//! success is never reused, as before.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gitacl_core::RepoKey;

/// A successful refresh or tip read younger than this is answered without waiting.
pub const READY_TTL: Duration = Duration::from_secs(5);
/// Past this age without a successful tip read, the instance is not ready.
pub const READY_MAX_AGE: Duration = Duration::from_secs(60);
/// Longest wait for a refresh in flight when a recent success is known.
pub const READY_WAIT: Duration = Duration::from_millis(400);
/// Longest wait for a refresh in flight when no success is known.
pub const READY_WAIT_UNKNOWN: Duration = Duration::from_secs(3);
/// Longest duration of one refresh: past it, the refresh is cancelled and recorded as failed,
/// so that a hung network call cannot leave it running forever.
pub const READY_REFRESH_TIMEOUT: Duration = Duration::from_secs(3);
/// Probes allowed to wait for the background refresh. Further probes answer from the last known
/// state without waiting, so a public flood cannot make a healthy instance fail its host check.
pub const READY_MAX_PROBES: usize = 16;

/// Outcome of one refresh.
#[derive(Clone, Debug)]
pub struct Probe {
    pub at: Instant,
    /// Served repository and tip checked; `None` without a fixed repository (multi-tenant).
    pub tip: Option<(RepoKey, String)>,
    /// `Err(reason)`: logged reason class, never returned in detail.
    pub outcome: Result<(), &'static str>,
}

/// What requests know about the tip, compared to the last refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    /// Same tip as the last refresh (or no fixed repository).
    Same,
    /// Requests saw another tip whose rules are loaded and valid.
    MovedValid,
    /// Requests saw another tip whose rules are invalid (everyone gets 503).
    MovedInvalid,
    /// Requests saw another tip whose rules are not loaded yet.
    MovedUnknown,
}

/// Decision for one probe.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// Answer now (`Ok`: 200), or `None`: wait for the refresh, then answer.
    pub now: Option<Result<(), &'static str>>,
    /// Start a refresh (if none is running).
    pub refresh: bool,
}

/// Answer from the known state, without waiting.
pub fn answer(
    last: Option<&Probe>,
    tip: Tip,
    tip_read: Option<Instant>,
    now: Instant,
) -> Result<(), &'static str> {
    answer_with_max_age(last, tip, tip_read, now, READY_MAX_AGE)
}

/// Answer from memory with a caller-provided freshness bound.
pub fn answer_with_max_age(
    last: Option<&Probe>,
    tip: Tip,
    tip_read: Option<Instant>,
    now: Instant,
    max_age: Duration,
) -> Result<(), &'static str> {
    if tip == Tip::MovedInvalid {
        return Err("rules unavailable");
    }
    let Some(p) = last else {
        return Err("not ready");
    };
    p.outcome?;
    // A tip-less success is produced by the multi-tenant control-plane probe. It cannot
    // establish that any repository is still reachable, so it must never be reused by a
    // saturated public probe. Multi-tenant probes wait for a fresh refresh instead.
    if p.tip.is_none() {
        return Err("not ready");
    }
    if age(p, tip_read, now) >= max_age {
        return Err("not ready");
    }
    Ok(())
}

/// Answer a probe that cannot wait for a refresh because all public probe slots are occupied.
///
/// A fixed repository can reuse a recent successful tip while a refresh is in flight. A
/// multi-tenant success has no tip to bind it to a repository, so it is usable for this fallback
/// only for the short refresh interval.
pub fn answer_saturated(
    last: Option<&Probe>,
    tip: Tip,
    tip_read: Option<Instant>,
    now: Instant,
) -> Result<(), &'static str> {
    answer_saturated_with_max_age(last, tip, tip_read, now, READY_MAX_AGE)
}

pub fn answer_saturated_with_max_age(
    last: Option<&Probe>,
    tip: Tip,
    tip_read: Option<Instant>,
    now: Instant,
    max_age: Duration,
) -> Result<(), &'static str> {
    if tip == Tip::MovedInvalid {
        return Err("rules unavailable");
    }
    let Some(p) = last else {
        return Err("not ready");
    };
    if p.tip.is_none() {
        p.outcome?;
        if now.saturating_duration_since(p.at) >= READY_TTL {
            return Err("not ready");
        }
        return Ok(());
    }
    answer_with_max_age(Some(p), tip, tip_read, now, max_age)
}

/// Age of the most recent successful tip read: the refresh's, or a request's on the same tip.
fn age(p: &Probe, tip_read: Option<Instant>, now: Instant) -> Duration {
    let last = match tip_read {
        Some(t) if t > p.at => t,
        _ => p.at,
    };
    now.saturating_duration_since(last)
}

/// Plan for a probe: answer now when the state is recent and unambiguous, otherwise refresh.
pub fn plan(last: Option<&Probe>, tip: Tip, tip_read: Option<Instant>, now: Instant) -> Plan {
    let refresh = match last {
        None => true,
        Some(p) => {
            p.outcome.is_err()
                || p.tip.is_none()
                || tip != Tip::Same
                || now.saturating_duration_since(p.at) >= READY_TTL
        }
    };
    let answer_now = match (tip, last) {
        // Invalid rules at the tip requests saw: the tip may have moved on since (fix pushed
        // upstream), only a refresh can tell.
        (Tip::MovedInvalid | Tip::MovedUnknown, _) | (_, None) => None,
        (_, Some(p)) if p.outcome.is_err() || p.tip.is_none() => None,
        (_, Some(p)) if age(p, tip_read, now) < READY_TTL => Some(Ok(())),
        _ => None,
    };
    Plan {
        now: answer_now,
        refresh,
    }
}

/// How long a probe that could not answer at once waits for the refresh.
pub fn wait_for(
    last: Option<&Probe>,
    tip: Tip,
    tip_read: Option<Instant>,
    now: Instant,
) -> Duration {
    match last {
        Some(p)
            if tip != Tip::MovedInvalid
                && p.tip.is_some()
                && p.outcome.is_ok()
                && age(p, tip_read, now) < READY_MAX_AGE =>
        {
            READY_WAIT
        }
        _ => READY_WAIT_UNKNOWN,
    }
}

/// Shared state: last refresh, single refresh in flight, completion signal.
pub struct Readiness {
    last: Mutex<Option<Probe>>,
    running: AtomicBool,
    pub done: tokio::sync::Notify,
    /// Probes in progress, at most [`READY_MAX_PROBES`].
    pub probes: tokio::sync::Semaphore,
}

impl Default for Readiness {
    fn default() -> Self {
        Readiness {
            last: Mutex::new(None),
            running: AtomicBool::new(false),
            done: tokio::sync::Notify::new(),
            probes: tokio::sync::Semaphore::new(READY_MAX_PROBES),
        }
    }
}

impl Readiness {
    pub fn last(&self) -> Option<Probe> {
        self.last.lock().unwrap().clone()
    }

    /// `true` if the caller must run the refresh (none was running).
    pub fn try_start(&self) -> bool {
        !self.running.swap(true, Ordering::SeqCst)
    }

    /// Records a finished refresh and wakes the probes waiting for it.
    pub fn finish(&self, probe: Probe) {
        *self.last.lock().unwrap() = Some(probe);
        self.running.store(false, Ordering::SeqCst);
        self.done.notify_waiters();
    }

    /// Record a request-scoped head-check failure. Only fixed-repository probes (`tip: Some(...)`)
    /// are downgraded; tip-less SaaS probes leave readiness intact so one tenant's bad rules or
    /// revoked token cannot fail the shared multi-tenant instance.
    pub fn fail(&self, reason: &'static str) {
        let mut last = self.last.lock().unwrap();
        let Some(previous) = last.as_ref().filter(|p| p.tip.is_some()) else {
            return;
        };
        *last = Some(Probe {
            at: Instant::now(),
            tip: previous.tip.clone(),
            outcome: Err(reason),
        });
        self.done.notify_waiters();
    }

    /// Refresh the fixed-repository readiness timestamp after a successful action. Tip-less
    /// SaaS readiness is intentionally left untouched to preserve M12's direct control-plane
    /// probe requirement.
    pub fn observe(&self, key: RepoKey, head: String) {
        let mut last = self.last.lock().unwrap();
        if last.as_ref().is_some_and(|p| p.tip.is_some()) {
            *last = Some(Probe {
                at: Instant::now(),
                tip: Some((key, head)),
                outcome: Ok(()),
            });
        }
    }

    /// Ends a refresh that could not complete (task cancelled): lets the next probe retry.
    pub fn abandon(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.done.notify_waiters();
    }

    /// Runs one refresh started by [`Readiness::try_start`], in its own task (a panic only
    /// abandons it) and for at most `limit` (then cancelled and recorded as failed).
    pub async fn refresh<F>(&self, probe: F, limit: Duration)
    where
        F: std::future::Future<Output = Probe> + Send + 'static,
    {
        let task = tokio::spawn(probe);
        let abort = task.abort_handle();
        match tokio::time::timeout(limit, task).await {
            Ok(Ok(p)) => self.finish(p),
            Ok(Err(_)) => self.abandon(),
            Err(_) => {
                abort.abort();
                tracing::warn!("/ready: background check timed out");
                self.finish(Probe {
                    at: Instant::now(),
                    tip: None,
                    outcome: Err("readiness check timed out"),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hung_refresh_is_recorded_as_failed_and_can_restart() {
        let r = Readiness::default();
        assert!(r.try_start());
        r.refresh(std::future::pending(), Duration::from_millis(50))
            .await;
        let last = r.last().unwrap();
        assert_eq!(last.outcome, Err("readiness check timed out"));
        assert_eq!(
            answer(Some(&last), Tip::Same, None, Instant::now()),
            Err("readiness check timed out")
        );
        // No longer marked running: the next probe starts a new refresh.
        assert!(r.try_start());
        let at = Instant::now();
        r.refresh(
            async move {
                Probe {
                    at,
                    tip: Some((key(), "h1".into())),
                    outcome: Ok(()),
                }
            },
            READY_REFRESH_TIMEOUT,
        )
        .await;
        assert_eq!(r.last().unwrap().outcome, Ok(()));
    }

    #[tokio::test]
    async fn panicking_refresh_is_abandoned() {
        let r = Readiness::default();
        assert!(r.try_start());
        r.refresh(async { panic!("probe") }, READY_REFRESH_TIMEOUT)
            .await;
        assert!(r.last().is_none());
        assert!(r.try_start());
    }

    fn key() -> RepoKey {
        gitacl_core::TenantContext {
            id: "default".into(),
            repo: "o/r".into(),
            branch: "main".into(),
        }
        .cache_key()
    }

    fn probe(at: Instant, outcome: Result<(), &'static str>) -> Probe {
        Probe {
            at,
            tip: Some((key(), "h1".into())),
            outcome,
        }
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn cold_start_waits_for_the_first_refresh() {
        let now = Instant::now();
        let p = plan(None, Tip::Same, None, now);
        assert_eq!(
            p,
            Plan {
                now: None,
                refresh: true
            }
        );
        assert_eq!(wait_for(None, Tip::Same, None, now), READY_WAIT_UNKNOWN);
        assert_eq!(answer(None, Tip::Same, None, now), Err("not ready"));
    }

    #[test]
    fn recent_success_answers_at_once() {
        let t0 = Instant::now();
        let last = probe(t0, Ok(()));
        let p = plan(Some(&last), Tip::Same, None, t0 + S(1));
        assert_eq!(
            p,
            Plan {
                now: Some(Ok(())),
                refresh: false
            }
        );
    }

    #[test]
    fn without_a_fixed_repository_every_probe_waits_for_a_refresh() {
        // Multi-tenant (M12): the control plane can stop at any time; a success is not reused.
        let t0 = Instant::now();
        let last = Probe {
            at: t0,
            tip: None,
            outcome: Ok(()),
        };
        let now = t0 + Duration::from_millis(100);
        assert_eq!(
            plan(Some(&last), Tip::Same, None, now),
            Plan {
                now: None,
                refresh: true
            }
        );
        assert_eq!(
            wait_for(Some(&last), Tip::Same, None, now),
            READY_WAIT_UNKNOWN
        );
        assert_eq!(answer(Some(&last), Tip::Same, None, now), Err("not ready"));
    }

    #[test]
    fn saturated_multi_tenant_probe_uses_only_a_recent_idle_success() {
        let t0 = Instant::now();
        let last = Probe {
            at: t0,
            tip: None,
            outcome: Ok(()),
        };
        assert_eq!(
            answer_saturated(Some(&last), Tip::Same, None, t0 + S(1)),
            Ok(())
        );
        assert_eq!(
            answer_saturated(Some(&last), Tip::Same, None, t0 + S(6)),
            Err("not ready")
        );
    }

    #[test]
    fn saturated_multi_tenant_probe_fails_closed_for_errors() {
        let t0 = Instant::now();
        let failed = Probe {
            at: t0,
            tip: None,
            outcome: Err("control plane unavailable"),
        };
        assert_eq!(
            answer_saturated(Some(&failed), Tip::Same, None, t0 + S(1)),
            Err("control plane unavailable")
        );
        let last = Probe {
            at: t0,
            tip: None,
            outcome: Ok(()),
        };
        assert_eq!(
            answer_saturated(Some(&last), Tip::MovedInvalid, None, t0 + S(1)),
            Err("rules unavailable")
        );
    }

    #[test]
    fn stale_success_refreshes_and_waits_briefly() {
        let t0 = Instant::now();
        let last = probe(t0, Ok(()));
        let now = t0 + S(10);
        let p = plan(Some(&last), Tip::Same, None, now);
        assert_eq!(
            p,
            Plan {
                now: None,
                refresh: true
            }
        );
        assert_eq!(wait_for(Some(&last), Tip::Same, None, now), READY_WAIT);
        // Refresh still running after the wait (josh-proxy saturated): last success holds.
        assert_eq!(answer(Some(&last), Tip::Same, None, now), Ok(()));
    }

    #[test]
    fn request_reads_keep_the_success_recent() {
        let t0 = Instant::now();
        let last = probe(t0, Ok(()));
        let now = t0 + S(70);
        // A request read the same tip 2 s ago: answered at once, refresh in the background.
        let p = plan(Some(&last), Tip::Same, Some(now - S(2)), now);
        assert_eq!(
            p,
            Plan {
                now: Some(Ok(())),
                refresh: true
            }
        );
        // Without it, a 70 s old success is not enough.
        assert_eq!(answer(Some(&last), Tip::Same, None, now), Err("not ready"));
        assert_eq!(
            wait_for(Some(&last), Tip::Same, None, now),
            READY_WAIT_UNKNOWN
        );
    }

    #[test]
    fn failure_is_never_trusted_without_a_new_refresh() {
        let t0 = Instant::now();
        let last = probe(t0, Err("rules unavailable"));
        let p = plan(Some(&last), Tip::Same, Some(t0 + S(1)), t0 + S(1));
        assert_eq!(
            p,
            Plan {
                now: None,
                refresh: true
            }
        );
        assert_eq!(
            wait_for(Some(&last), Tip::Same, None, t0 + S(1)),
            READY_WAIT_UNKNOWN
        );
        assert_eq!(
            answer(Some(&last), Tip::Same, None, t0 + S(1)),
            Err("rules unavailable")
        );
    }

    #[test]
    fn tip_with_invalid_rules_waits_for_the_refresh() {
        let t0 = Instant::now();
        let last = probe(t0, Ok(()));
        let now = t0 + S(1);
        let p = plan(Some(&last), Tip::MovedInvalid, None, now);
        assert_eq!(
            p,
            Plan {
                now: None,
                refresh: true
            }
        );
        assert_eq!(
            wait_for(Some(&last), Tip::MovedInvalid, None, now),
            READY_WAIT_UNKNOWN
        );
        // Refresh not finished in time: not ready.
        assert_eq!(
            answer(Some(&last), Tip::MovedInvalid, None, now),
            Err("rules unavailable")
        );
    }

    #[test]
    fn moved_tip_with_valid_rules_is_ready() {
        let t0 = Instant::now();
        let last = probe(t0, Ok(()));
        let p = plan(Some(&last), Tip::MovedValid, None, t0 + S(1));
        assert_eq!(p.now, Some(Ok(())));
        assert!(p.refresh);
    }

    #[test]
    fn moved_tip_not_loaded_waits_for_the_refresh() {
        let t0 = Instant::now();
        let last = probe(t0, Ok(()));
        let p = plan(Some(&last), Tip::MovedUnknown, None, t0 + S(1));
        assert_eq!(p.now, None);
        assert!(p.refresh);
        assert_eq!(
            wait_for(Some(&last), Tip::MovedUnknown, None, t0 + S(1)),
            READY_WAIT
        );
    }

    #[tokio::test]
    async fn single_refresh_in_flight() {
        let r = Readiness::default();
        assert!(r.try_start());
        assert!(!r.try_start());
        let waiter = r.done.notified();
        tokio::pin!(waiter);
        waiter.as_mut().enable();
        r.finish(probe(Instant::now(), Ok(())));
        waiter.await;
        assert!(r.last().is_some_and(|p| p.outcome.is_ok()));
        assert!(r.try_start());
        r.abandon();
        assert!(r.try_start());
    }

    #[test]
    fn fail_ignores_tipless_saas_probe_but_fails_fixed_repo_probe() {
        let r = Readiness::default();
        assert!(r.try_start());
        r.finish(Probe {
            at: Instant::now(),
            tip: None,
            outcome: Ok(()),
        });
        r.fail("rules unavailable");
        let last_saas = r.last().unwrap();
        assert_eq!(last_saas.outcome, Ok(()));
        assert_eq!(
            answer_saturated(Some(&last_saas), Tip::Same, None, Instant::now()),
            Ok(())
        );

        assert!(r.try_start());
        r.finish(probe(Instant::now(), Ok(())));
        r.fail("rules unavailable");
        let last_fixed = r.last().unwrap();
        assert_eq!(last_fixed.outcome, Err("rules unavailable"));
        assert_eq!(
            answer(Some(&last_fixed), Tip::Same, None, Instant::now()),
            Err("rules unavailable")
        );
    }
}
