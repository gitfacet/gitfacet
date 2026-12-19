//! Per-facet asynchronous single-flight coordination.

use gitacl_core::{EngineError, ProjectOutcome, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::{Mutex, Notify};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct SingleflightKey {
    pub head: gitacl_core::Oid,
    pub rebuild: bool,
    pub repo: gitacl_core::RepoKey,
    pub filter_hash: Sha256,
    pub branch: String,
}

struct Flight {
    result: Mutex<Option<Result<ProjectOutcome, EngineError>>>,
    done: Notify,
}

struct LeaderGuard {
    flights: Arc<Mutex<HashMap<SingleflightKey, Arc<Flight>>>>,
    depth: Arc<AtomicUsize>,
    key: Option<SingleflightKey>,
    flight: Arc<Flight>,
}

impl LeaderGuard {
    fn disarm(mut self) {
        self.key = None;
    }
}

impl Drop for LeaderGuard {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else { return };
        let flights = self.flights.clone();
        let depth = self.depth.clone();
        let flight = self.flight.clone();
        tokio::spawn(async move {
            *flight.result.lock().await = Some(Err(EngineError::Internal));
            flight.done.notify_waiters();
            flights.lock().await.remove(&key);
            depth.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

#[derive(Clone, Default)]
pub struct Singleflight {
    flights: Arc<Mutex<HashMap<SingleflightKey, Arc<Flight>>>>,
    depth: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Singleflight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Singleflight")
            .field("queue_depth", &self.queue_depth())
            .finish()
    }
}

impl Singleflight {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn queue_depth(&self) -> usize {
        self.depth.load(Ordering::Acquire)
    }

    pub async fn purge(&self, repo_key: &str, tenant: bool) {
        let prefix = format!("{repo_key}\0");
        let mut flights = self.flights.lock().await;
        flights.retain(|key, _| {
            if tenant {
                !key.repo.as_str().starts_with(&prefix)
            } else {
                key.repo.as_str() != repo_key
            }
        });
    }

    pub async fn run<F, Fut>(
        &self,
        key: SingleflightKey,
        operation: F,
    ) -> Result<ProjectOutcome, EngineError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ProjectOutcome, EngineError>>,
    {
        let (flight, leader) = {
            let mut flights = self.flights.lock().await;
            if let Some(existing) = flights.get(&key) {
                (existing.clone(), false)
            } else {
                let flight = Arc::new(Flight {
                    result: Mutex::new(None),
                    done: Notify::new(),
                });
                flights.insert(key.clone(), flight.clone());
                self.depth.fetch_add(1, Ordering::AcqRel);
                (flight, true)
            }
        };
        if leader {
            let guard = LeaderGuard {
                flights: self.flights.clone(),
                depth: self.depth.clone(),
                key: Some(key.clone()),
                flight: flight.clone(),
            };
            let result = operation().await;
            *flight.result.lock().await = Some(result.clone());
            flight.done.notify_waiters();
            self.flights.lock().await.remove(&key);
            self.depth.fetch_sub(1, Ordering::AcqRel);
            guard.disarm();
            result
        } else {
            loop {
                let notified = flight.done.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Some(result) = flight.result.lock().await.clone() {
                    return result;
                }
                notified.await;
            }
        }
    }
}
