#![allow(dead_code)]
//! Shared helpers for integration tests. Each test gets its own session dir so it
//! never touches a real backdesk session. Run with `--test-threads=1`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct TestDir {
    pub dir: tempfile::TempDir,
}

impl TestDir {
    /// Creates a temp session dir and points BACKDESK_RUNTIME_DIR at it.
    pub fn new() -> TestDir {
        let dir = tempfile::Builder::new().prefix("bdt").tempdir_in("/tmp").unwrap();
        // SAFETY: tests run single-threaded (--test-threads=1).
        unsafe {
            std::env::set_var("BACKDESK_RUNTIME_DIR", dir.path());
            std::env::set_var("BACKDESK_BIN", env!("CARGO_BIN_EXE_backdesk"));
            std::env::set_var("BACKDESK_PROFILE_DIR", dir.path().join("profiles"));
        }
        TestDir { dir }
    }
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// Polls `f` until it returns true or `timeout` passes.
pub fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f()
}

pub fn unit_active(unit: &str) -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_backdesk"))
}
