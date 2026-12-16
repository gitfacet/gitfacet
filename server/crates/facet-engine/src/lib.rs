//! Native Git materialized facet engine.

mod error;
pub mod layout;
pub mod maintenance;
pub mod mapping;
pub mod periods_codec;
pub mod policy_store;
pub mod refs;
pub mod sync;
pub mod types;

use std::path::PathBuf;
use std::time::Duration;

pub use error::EngineError;
pub use gitacl_core::{
    Checkpoint, EngineHealth, FacetKey, FacetPeriods, FanoutOutcome, FanoutRequest, FanoutTarget,
    FreshnessDecision, FreshnessRequest, MainSync, NeverServeReason, ObjectFormat, Oid, PeriodRule,
    ProjectOutcome, ProjectRequest, ProjectionMode, ReplayCommitInput, ReplayOutcome,
    ReplayRequest, Sha256,
};

/// Runtime budgets and storage settings for [`FacetEngine`].
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub cache_root: PathBuf,
    pub max_history_commits: usize,
    pub max_rule_bytes: usize,
    pub max_periods: usize,
    pub max_rebuild_wall_time: Duration,
    pub sync_budget: Duration,
    pub ancestry_max_commits: usize,
    pub ancestry_max_bytes: usize,
    pub disk_reserve_ratio: f64,
    pub fanout_concurrency: usize,
    pub proactive_max_k: Option<usize>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            cache_root: PathBuf::from("/cache"),
            max_history_commits: 200_000,
            max_rule_bytes: 64 * 1024,
            max_periods: 5_000,
            max_rebuild_wall_time: Duration::from_secs(300),
            sync_budget: Duration::from_secs(30),
            ancestry_max_commits: 100,
            ancestry_max_bytes: 50 * 1024 * 1024,
            disk_reserve_ratio: 0.40,
            fanout_concurrency: 8,
            proactive_max_k: None,
        }
    }
}

/// Engine handle. Projection internals are added in later implementation waves.
#[derive(Clone, Debug)]
pub struct FacetEngine {
    pub config: EngineConfig,
}

impl FacetEngine {
    pub fn new(config: EngineConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }
}
