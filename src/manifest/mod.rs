pub mod blob;
pub mod gc;
pub mod record;
pub mod rollback;
pub mod snapshot;

pub use blob::{read_blob, store_blob};
pub use gc::{gc, GcReport, RETENTION_SECS};
pub use record::{record_path, FileType, PathRecord, StepManifest};
pub use rollback::{
    prune_manifests_from, recover_snapshot, rollback, rollback_latest, RollbackReport,
};
pub use snapshot::{
    list_guard_set_paths, reconcile, snapshot_guard_set, FileFingerprint, GuardSetSnapshot,
    ReconcileResult, MAX_GUARD_SET_FILES, MAX_PER_FILE_BYTES, MAX_TOTAL_BLOB_BYTES,
};

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::path::PathBuf;

pub(crate) fn validate_session_id(session: &str) -> Result<(), ManifestError> {
    if session.is_empty()
        || matches!(session, "." | "..")
        || session.contains(['/', '\\', ':', '\0'])
    {
        return Err(ManifestError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid session name",
        )));
    }
    Ok(())
}

/// Coordinates blob publication with garbage collection across DevCode processes.
pub(crate) struct StateLock {
    file: File,
}

impl StateLock {
    pub(crate) fn shared(root: &Path) -> Result<Self, ManifestError> {
        let state_dir = crate::state::dir(root);
        fs::create_dir_all(&state_dir).map_err(ManifestError::Storage)?;
        let file = lock_file(&state_dir)?;
        file.lock_shared().map_err(ManifestError::Storage)?;
        Ok(Self { file })
    }

    pub(crate) fn try_exclusive(state_dir: &Path) -> Result<Option<Self>, ManifestError> {
        let file = lock_file(state_dir)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(ManifestError::Storage(error)),
        }
    }
}

impl Drop for StateLock {
    /// Closing the file is not enough: a child that another thread forks at this moment shares the
    /// open file, and would hold the lock until it runs its program.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn lock_file(state_dir: &Path) -> Result<File, ManifestError> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(state_dir.join("gc.lock"))
        .map_err(ManifestError::Storage)
}

#[derive(Debug)]
pub enum ManifestError {
    Storage(std::io::Error),
    BlobNotFound {
        hash: String,
        source: std::io::Error,
    },
    ManifestNotFound {
        session_id: String,
        step_id: usize,
    },
    IncompleteStepRecord {
        step_id: usize,
    },
    Conflict {
        path: PathBuf,
        reason: String,
    },
    PartialRecovery {
        restored: Vec<PathBuf>,
        failed_path: PathBuf,
        source: std::io::Error,
    },
    BudgetExceeded(String),
    UnreadableFile {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Another DevCode process uses the state, so garbage collection did not run.
    Busy,
    Serialization(serde_json::Error),
    Io(std::io::Error),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Storage(err) => write!(f, "manifest storage error: {}", err),
            ManifestError::BlobNotFound { hash, source } => {
                write!(f, "blob '{}' not found: {}", hash, source)
            }
            ManifestError::ManifestNotFound {
                session_id,
                step_id,
            } => {
                write!(
                    f,
                    "manifest not found for session '{}' step {}",
                    session_id, step_id
                )
            }
            ManifestError::IncompleteStepRecord { step_id } => {
                write!(
                    f,
                    "step {} record is incomplete (missing post-state)",
                    step_id
                )
            }
            ManifestError::Conflict { path, reason } => {
                write!(f, "conflict detected on '{}': {}", path.display(), reason)
            }
            ManifestError::PartialRecovery {
                restored,
                failed_path,
                source,
            } => {
                write!(
                    f,
                    "partial recovery: restored {} paths, failed at '{}': {}",
                    restored.len(),
                    failed_path.display(),
                    source
                )
            }
            ManifestError::BudgetExceeded(msg) => write!(f, "guard-set budget exceeded: {}", msg),
            ManifestError::UnreadableFile { path, source } => {
                write!(f, "unreadable file '{}': {}", path.display(), source)
            }
            ManifestError::Busy => {
                write!(f, "garbage collection skipped because state is in use")
            }
            ManifestError::Serialization(err) => write!(f, "manifest serialization error: {}", err),
            ManifestError::Io(err) => write!(f, "I/O error in manifest engine: {}", err),
        }
    }
}

impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ManifestError::Storage(err) | ManifestError::Io(err) => Some(err),
            ManifestError::UnreadableFile { source, .. } => Some(source),
            ManifestError::BlobNotFound { source, .. } => Some(source),
            ManifestError::PartialRecovery { source, .. } => Some(source),
            ManifestError::Serialization(err) => Some(err),
            _ => None,
        }
    }
}

#[cfg(test)]
mod lock_tests {
    use super::StateLock;

    #[test]
    fn a_released_lock_is_free_while_a_forked_child_holds_the_file() {
        let state = tempfile::tempdir().unwrap();
        let lock = StateLock::try_exclusive(state.path()).unwrap().unwrap();
        // A child that another thread forks shares the open file until it runs its program.
        let _inherited = lock.file.try_clone().unwrap();
        drop(lock);
        assert!(StateLock::try_exclusive(state.path()).unwrap().is_some());
    }
}
