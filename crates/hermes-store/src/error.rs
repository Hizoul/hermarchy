//! Error type shared by the store.

use std::fmt;

/// Everything that can go wrong while opening or driving the store.
#[derive(Debug)]
pub enum StoreError {
    /// Filesystem failure (config dir creation, permission hardening).
    Io(std::io::Error),
    /// SQLite failure from rusqlite.
    Sql(rusqlite::Error),
    /// The database on disk has a `user_version` newer than this build knows.
    /// Opening is refused — never wiped, matching mobile's
    /// `fallbackToDestructiveMigration(false)` stance.
    DbTooNew {
        /// Version found on disk.
        found: i32,
        /// Highest version this build can migrate to.
        latest: i32,
    },
    /// Neither `XDG_CONFIG_HOME` nor `HOME` is set, so the default db
    /// location cannot be resolved.
    NoConfigDir,
    /// The store's owning thread is gone (store dropped) before the job ran.
    Closed,
    /// A profile file (`profiles.toml` / `secrets.toml`) exists but cannot be
    /// read or parsed. The file is never wiped — fixing it is a user action
    /// (same stance as the mobile migration policy / DbTooNew).
    ProfileFile {
        /// Which file failed.
        file: &'static str,
        /// Parse/read failure detail.
        message: String,
    },
    /// A profile file's `version` is newer than this build knows; opening is
    /// refused instead of guessing at newer semantics.
    ProfilesTooNew {
        file: &'static str,
        found: u8,
        latest: u8,
    },
    /// A profile write or selection was rejected by local validation.
    InvalidProfile(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "store i/o error: {e}"),
            StoreError::Sql(e) => write!(f, "store sqlite error: {e}"),
            StoreError::DbTooNew { found, latest } => write!(
                f,
                "store database too new: user_version {found} > supported {latest} \
                 (refusing to open rather than migrate destructively)"
            ),
            StoreError::NoConfigDir => {
                write!(
                    f,
                    "cannot resolve config dir: XDG_CONFIG_HOME and HOME are both unset"
                )
            }
            StoreError::Closed => write!(f, "store is closed"),
            StoreError::ProfileFile { file, message } => {
                write!(
                    f,
                    "cannot read {file}: {message} (refusing to wipe; fix or remove the file)"
                )
            }
            StoreError::ProfilesTooNew {
                file,
                found,
                latest,
            } => write!(
                f,
                "{file} too new: version {found} > supported {latest} \
                 (refusing to open rather than guess at newer schema)"
            ),
            StoreError::InvalidProfile(msg) => write!(f, "invalid profile: {msg}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io(e) => Some(e),
            StoreError::Sql(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sql(e)
    }
}
