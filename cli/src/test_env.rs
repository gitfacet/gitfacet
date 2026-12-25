//! Process environment for unit tests, shared by the library and the binary.

use std::path::{Path, PathBuf};

pub struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    pub fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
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

pub fn set_config_dir(dir: &Path) -> EnvGuard {
    EnvGuard::set("GF_CONFIG_DIR", dir)
}

/// Tests share the process environment (`GF_CONFIG_DIR`, `GIT_CONFIG_GLOBAL`): serialize them.
pub fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn temp_config_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "gfct-test-{tag}-{}-{:08x}",
        std::process::id(),
        getrandom::u32().unwrap()
    ))
}
