use crate::gate::GateError;
use crate::manifest::blob::hash_bytes;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const GENESIS_PREV_SHA: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp: u64,
    pub actor: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub skipped_checks: Vec<String>,
    pub files: Vec<PathBuf>,
    pub diff_sha: String,
    pub prev_entry_sha: String,
    pub reason: String,
}

/// Appends a hash-chained JSON entry to `audit.log` in the project state dir.
fn append_audit_entry(
    root: &Path,
    actor: &str,
    action: &str,
    skipped_checks: Vec<String>,
    files: &[PathBuf],
    diff_sha: &str,
    reason: &str,
) -> std::io::Result<()> {
    let audit_dir = crate::state::dir(root);
    fs::create_dir_all(&audit_dir)?;
    let audit_path = audit_dir.join("audit.log");

    let mut file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(&audit_path)?;
    // Held until the entry is written: another session must chain to this entry.
    file.lock()?;
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    let last_line = content.lines().rfind(|line| !line.trim().is_empty());
    let prev_sha = last_line.map_or_else(
        || GENESIS_PREV_SHA.to_string(),
        |line| hash_bytes(line.as_bytes()),
    );

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let entry = AuditEntry {
        timestamp,
        actor: actor.to_string(),
        action: action.to_string(),
        skipped_checks,
        files: files
            .iter()
            .map(|file| crate::platform::slashed(file).into())
            .collect(),
        diff_sha: diff_sha.to_string(),
        prev_entry_sha: prev_sha,
        reason: reason.to_string(),
    };

    let line = serde_json::to_string(&entry)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;

    writeln!(file, "{}", line)?;
    file.flush()?;
    file.sync_all()?;

    if let Ok(dir) = fs::File::open(&audit_dir) {
        let _ = dir.sync_all();
    }

    Ok(())
}

/// Appends a hash-chained `OVERRIDE_SKIP_TESTS` entry to `audit.log`.
pub fn append_skip_tests_audit(
    root: &Path,
    actor: &str,
    files: &[PathBuf],
    diff_sha: &str,
    reason: &str,
) -> std::io::Result<()> {
    append_audit_entry(
        root,
        actor,
        "OVERRIDE_SKIP_TESTS",
        vec!["test_command".to_string()],
        files,
        diff_sha,
        reason,
    )
}

/// Appends a hash-chained `OVERRIDE_NO_SNAPSHOT` entry to `audit.log` (ARCH §6.4.5, PRD FR-3.2).
pub fn append_override_no_snapshot_audit(
    root: &Path,
    actor: &str,
    command: &str,
    unprotected_paths: &[PathBuf],
    reason: &str,
) -> std::io::Result<()> {
    append_audit_entry(
        root,
        actor,
        "OVERRIDE_NO_SNAPSHOT",
        vec!["guard_set_snapshot".to_string()],
        unprotected_paths,
        &hash_bytes(command.as_bytes()),
        reason,
    )
}

/// Returns an error if an entry is corrupt or does not match the hash in the entry after it.
/// Entries cut from the end, a changed last entry and a deleted log pass: detecting those needs
/// the anchors of ARCH §5.2, which are deferred (FUTURE F3).
pub fn verify_audit_chain(root: &Path) -> Result<(), GateError> {
    let audit_path = crate::state::dir(root).join("audit.log");
    if !audit_path.exists() {
        return Ok(());
    }

    let mut file = fs::File::open(&audit_path).map_err(GateError::Io)?;
    // Wait for a session that is writing an entry.
    file.lock_shared().map_err(GateError::Io)?;
    let mut content = String::new();
    file.read_to_string(&mut content).map_err(GateError::Io)?;
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();

    let mut expected_prev = GENESIS_PREV_SHA.to_string();

    for (idx, line) in lines.iter().enumerate() {
        let entry: AuditEntry = serde_json::from_str(line).map_err(|e| {
            GateError::AuditLogTampered(format!("line {}: invalid JSON ({})", idx + 1, e))
        })?;

        if entry.prev_entry_sha != expected_prev {
            return Err(GateError::AuditChainBroken {
                line: idx + 1,
                expected: expected_prev,
                found: entry.prev_entry_sha,
            });
        }

        expected_prev = hash_bytes(line.as_bytes());
    }

    Ok(())
}
