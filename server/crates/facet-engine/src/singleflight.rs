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
    pub repo: gitacl_core::RepoKey,
    pub filter_hash: Sha256,
    pub branch: String,
}

struct Flight {
    result: Mutex<Option<Result<ProjectOutcome, EngineError>>>,
    done: Notify,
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
            let result = operation().await;
            *flight.result.lock().await = Some(result.clone());
            flight.done.notify_waiters();
            self.flights.lock().await.remove(&key);
            self.depth.fetch_sub(1, Ordering::AcqRel);
            result
        } else {
            loop {
                if let Some(result) = flight.result.lock().await.clone() {
                    return result;
                }
                flight.done.notified().await;
            }
        }
    }
}
