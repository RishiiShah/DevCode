use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeClass {
    ClassA,
    ClassC,
}

/// Recognizes derived build/cache/bytecode artifacts (e.g. `__pycache__/`, `*.pyc`, `target/`)
/// that should not count as source edits or stale test runs. Git-tracked files are never artifacts.
pub struct ArtifactFilter<'a> {
    root: &'a Path,
    /// Loaded only when a path name matches, so ordinary edits never run Git.
    tracked: OnceCell<HashSet<PathBuf>>,
}

impl<'a> ArtifactFilter<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self {
            root,
            tracked: OnceCell::new(),
        }
    }

    /// `path` is relative to the workspace root.
    pub fn is_artifact(&self, path: &Path) -> bool {
        has_artifact_name(path)
            && !self
                .tracked
                .get_or_init(|| tracked_files(self.root))
                .contains(path)
    }
}

/// Empty outside a Git repository.
fn tracked_files(root: &Path) -> HashSet<PathBuf> {
    std::process::Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--cached"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            output
                .stdout
                .split(|b| *b == 0)
                .filter(|name| !name.is_empty())
                .map(|name| PathBuf::from(crate::platform::os_from_bytes(name)))
                .collect()
        })
        .unwrap_or_default()
}

fn has_artifact_name(path: &Path) -> bool {
    // Tools own these names, so they are derived at any depth.
    const CACHE_DIRS: &[&str] = &[
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".tox",
        ".nox",
        "node_modules",
        ".cache",
        ".next",
        ".turbo",
        ".parcel-cache",
        ".venv",
    ];
    // Source trees also use these names (`src/build/`), so only the top level is derived.
    const OUTPUT_DIRS: &[&str] = &["target", "dist", "build"];
    let mut dirs = path.parent().into_iter().flat_map(Path::components);
    if dirs
        .clone()
        .next()
        .is_some_and(|c| OUTPUT_DIRS.iter().any(|d| c.as_os_str() == *d))
        || dirs.any(|c| CACHE_DIRS.iter().any(|d| c.as_os_str() == *d))
    {
        return true;
    }
    if path.file_name().is_some_and(|n| n == ".DS_Store") {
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

#[cfg(test)]
mod tests {
    use super::ArtifactFilter;
    use std::path::Path;

    #[test]
    fn output_dirs_are_artifacts_only_at_the_top_level_and_never_when_tracked() {
        let dir = tempfile::tempdir().unwrap();
        let check = |path: &str| ArtifactFilter::new(dir.path()).is_artifact(Path::new(path));
        for path in [
            "target/a",
            "dist/a.js",
            "build/a.o",
            "pkg/__pycache__/a.pyc",
        ] {
            assert!(check(path), "{path}");
        }
        for path in [
            "src/build/mod.rs",
            "src/dist/a.rs",
            "src/target.rs",
            "build",
        ] {
            assert!(!check(path), "{path}");
        }

        std::fs::create_dir(dir.path().join("build")).unwrap();
        std::fs::write(dir.path().join("build/tracked.sh"), "").unwrap();
        for args in [&["init"][..], &["add", "-f", "build/tracked.sh"]] {
            assert!(std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success());
        }
        assert!(!check("build/tracked.sh"));
        assert!(check("build/other.o"));
    }
}
