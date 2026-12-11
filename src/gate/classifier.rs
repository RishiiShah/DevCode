use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeClass {
    ClassA,
    ClassC,
}

/// Returns true for derived build/cache/bytecode artifacts (e.g. `__pycache__/`, `*.pyc`,
/// `target/`, `node_modules/`) that should not count as source edits or stale test runs.
pub fn is_generated_artifact(path: &Path) -> bool {
    const ARTIFACT_DIRS: &[&str] = &[
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".tox",
        ".nox",
        "target",
        "node_modules",
        "dist",
        "build",
        ".cache",
        ".next",
        ".turbo",
        ".parcel-cache",
        ".venv",
    ];
    if path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        ARTIFACT_DIRS.iter().any(|d| s == *d)
    }) {
        return true;
    }
    if path
        .file_name()
        .is_some_and(|n| n.to_string_lossy() == ".DS_Store")
    {
        return true;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "pyc" | "pyo"))
}

/// Classifies a set of file diffs.
/// Class C only when the change is whitespace-only (equal after stripping whitespace).
/// Everything else is Class A. Class B is empty.
pub fn classify_diff(modified_files: &[(PathBuf, String, String)]) -> ChangeClass {
    if modified_files.is_empty() {
        return ChangeClass::ClassC;
    }

    let is_all_whitespace = modified_files.iter().all(|(_, old_text, new_text)| {
        let old_clean: String = old_text.chars().filter(|c| !c.is_whitespace()).collect();
        let new_clean: String = new_text.chars().filter(|c| !c.is_whitespace()).collect();
        old_clean == new_clean
    });

    if is_all_whitespace {
        ChangeClass::ClassC
    } else {
        ChangeClass::ClassA
    }
}
