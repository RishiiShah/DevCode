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

/// Only unchanged text is inert. Whitespace can change token boundaries and behavior.
pub fn classify_diff(modified_files: &[(PathBuf, String, String)]) -> ChangeClass {
    if modified_files
        .iter()
        .all(|(_, old, new)| old == new && !old.contains('\u{FFFD}'))
    {
        ChangeClass::ClassC
    } else {
        ChangeClass::ClassA
    }
}
