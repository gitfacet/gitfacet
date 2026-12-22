//! Self-hosted GitFacet runner. The wire contract is documented in `docs/self-hosted-runners.md`.
pub mod config;
pub mod executor;
pub mod job;
pub mod policy;
pub mod process;
pub mod protocol;
pub mod redact;
pub mod runner;
