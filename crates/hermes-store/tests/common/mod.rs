//! Shared helpers for hermes-store integration tests: throwaway db dirs.

// Test-crate helpers: not every test target uses every helper, and clippy
// runs with -D warnings.
#![allow(dead_code)]

use hermes_store::{Message, Role};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A unique temp dir removed on drop (fresh container tmp is fine; this
/// keeps tests parallel-safe even outside podman).
pub struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

static NEXT: AtomicU64 = AtomicU64::new(0);

pub fn temp_dir(tag: &str) -> TempDirGuard {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "hermes-store-test-{tag}-{}-{id}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDirGuard { path }
}

/// Message with entity defaults (mobile `toEntity` parity).
pub fn msg(id: &str, session_id: &str, role: Role, content: &str, timestamp: i64) -> Message {
    Message::new(
        id.to_string(),
        session_id.to_string(),
        role,
        content.to_string(),
        timestamp,
    )
}

/// Canonical server transcript id (`RestMessageId.of`).
pub fn rest_id(session_id: &str, row_key: i64) -> String {
    format!("rest-{session_id}-{row_key}")
}
