//! The control-plane mock (see `mock`) with the real `gfct` binary.

use std::path::Path;
use std::process::Output;

#[path = "mock.rs"]
mod mock;
pub use mock::*;

pub fn gfct_env(dir: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
    run(env!("CARGO_BIN_EXE_gfct"), dir, args, env, stdin)
}

pub fn gfct(dir: &Path, args: &[&str]) -> Output {
    gfct_env(dir, args, &[], "")
}
