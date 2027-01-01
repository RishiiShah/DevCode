pub mod audit;
pub mod classifier;
pub mod tool_log;

pub use audit::{append_skip_tests_audit, verify_audit_chain, AuditEntry, GENESIS_PREV_SHA};
pub use classifier::{classify_diff, ArtifactFilter, ChangeClass};
pub use tool_log::{ToolKind, ToolLog, ToolLogEntry};

use crate::config::Config;
use crate::gate::tool_log::UNREADABLE_MANIFEST;
use globset::Glob;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckStatus {
    Fresh,
    Stale,
    NotRun,
    Failed(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationSummary {
    pub test_command: Option<String>,
    pub status: CheckStatus,
    pub classification: ChangeClass,
    pub test_files_touched: Vec<PathBuf>,
    pub agent_test_paths: Vec<PathBuf>,
    pub test_lines_added: usize,
    pub test_lines_removed: usize,
    pub existing_tests_red_green: bool,
    pub generated_artifacts: Vec<PathBuf>,
}

impl fmt::Display for VerificationSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Verification Summary:")?;
        let cmd = self.test_command.as_deref().unwrap_or("<none configured>");
        let status_str = match &self.status {
            CheckStatus::Fresh => "fresh (passed after last edit)".to_string(),
            CheckStatus::Stale => "stale (edits were made after this run)".to_string(),
            CheckStatus::NotRun => "not run".to_string(),
            CheckStatus::Failed(code) => format!("failed (exit code: {})", code),
        };
        writeln!(f, "  Test Command: '{}' -> [{}]", cmd, status_str)?;
        let class_str = match self.classification {
            ChangeClass::ClassA => "Class A (Behavior/API/Config: tests required)",
            ChangeClass::ClassC => "Class C (Unchanged: exempt from tests)",
        };
        writeln!(f, "  Classification: {}", class_str)?;
        if !self.test_files_touched.is_empty() {
            writeln!(f, "  Test Files Touched: {:?}", self.test_files_touched)?;
        }
        if !self.agent_test_paths.is_empty() {
            let paths = self
                .agent_test_paths
                .iter()
                .map(|p| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                f,
                "Tests changed by the agent: {} file(s), +{}/-{} lines: {}. Review them; passing tests here were written in the same run.",
                self.agent_test_paths.len(),
                self.test_lines_added,
                self.test_lines_removed,
                paths
            )?;
        } else if self.existing_tests_red_green {
            writeln!(
                f,
                "No tests changed by the agent. Gate satisfied by a failing-then-passing run of the existing tests."
            )?;
        }
        if !self.generated_artifacts.is_empty() {
            let artifacts = self
                .generated_artifacts
                .iter()
                .map(|p| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                f,
                "Generated artifacts (excluded from source gate): {}",
                artifacts
            )?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum GateError {
    AuditChainBroken {
        line: usize,
        expected: String,
        found: String,
    },
    AuditLogTampered(String),
    MissingTestAssertion(String),
    TestCommandNotRun,
    TestCommandStale,
    TestCommandFailed(i32),
    SuspiciousTestChange(String),
    PolicyTampering(String),
    DuplicateDefinition(String),
    UnapprovedDependency(String),
    Io(std::io::Error),
}

impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GateError::AuditChainBroken {
                line,
                expected,
                found,
            } => {
                write!(
                    f,
                    "audit chain broken at line {}: expected prev_sha '{}', found '{}'",
                    line, expected, found
                )
            }
            GateError::AuditLogTampered(msg) => {
                write!(f, "audit log tampered or corrupted: {}", msg)
            }
            GateError::MissingTestAssertion(msg) => write!(f, "gate rejected: {}", msg),
            GateError::TestCommandNotRun => write!(f, "gate rejected: test command was not run"),
            GateError::TestCommandStale => {
                write!(
                    f,
                    "gate rejected: test command is stale (edits occurred after last test run)"
                )
            }
            GateError::TestCommandFailed(code) => {
                write!(
                    f,
                    "gate rejected: test command failed with exit code {}",
                    code
                )
            }
            GateError::SuspiciousTestChange(msg) => {
                write!(f, "gate rejected (suspicious test weakening): {}", msg)
            }
            GateError::PolicyTampering(msg) => {
                write!(f, "gate rejected (verification policy tampering): {}", msg)
            }
            GateError::DuplicateDefinition(msg) => {
                write!(f, "gate rejected (duplicate top-level definition): {}", msg)
            }
            GateError::UnapprovedDependency(msg) => write!(
                f,
                "gate rejected (unapproved dependency): {}. Remove it, or undo the run with `devcode rollback`",
                msg
            ),
            GateError::Io(e) => write!(f, "I/O error in gate: {}", e),
        }
    }
}

impl GateError {
    /// Explain a rejection without changing the gate or running a command.
    pub fn guidance(&self, root: &std::path::Path, command: Option<&str>) -> String {
        if matches!(self, Self::MissingTestAssertion(_)) {
            return match command {
                Some(cmd) => format!("{self} Then run `{cmd}`."),
                None => self.to_string(),
            };
        }
        if !matches!(
            self,
            Self::TestCommandNotRun | Self::TestCommandStale | Self::TestCommandFailed(_)
        ) {
            return self.to_string();
        }
        if let Some(cmd) = command {
            return format!("{self}. Run `{cmd}` after the last edit and ensure it passes.");
        }
        let next = match crate::config::detect_test_command(root) {
            Some(cmd) => {
                format!("Review `{cmd}` and set verification.test_command in .devcode.json.")
            }
            None => "Set verification.test_command in .devcode.json to the project's test command."
                .to_string(),
        };
        if matches!(self, Self::TestCommandNotRun) {
            return format!("No test command is configured. {next}");
        }
        format!("{self}. {next}")
    }
}

impl std::error::Error for GateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            GateError::Io(e) => Some(e),
            _ => None,
        }
    }
}

pub fn evaluate_gate(
    root: &Path,
    config: &Config,
    tool_log: &ToolLog,
    modified_files: &[(PathBuf, String, String)],
    skip_tests: bool,
    skip_reason: Option<&str>,
    diff_sha: &str,
) -> Result<VerificationSummary, GateError> {
    verify_audit_chain(root)?;

    for (path, old, new) in modified_files {
        let name = crate::platform::slashed(path);
        let unread = (name.clone(), UNREADABLE_MANIFEST.to_string());
        let unread = tool_log.unapproved_dependencies.contains(&unread);
        for dep in crate::discipline::added_dependencies(path, old, new) {
            let key = (name.clone(), dep);
            if unread || tool_log.unapproved_dependencies.contains(&key) {
                return Err(GateError::UnapprovedDependency(format!(
                    "'{}' in '{}'",
                    key.1, key.0
                )));
            }
        }
    }
    // A manifest that is still unreadable, such as a dangling link, shows no content change.
    for (name, dep) in &tool_log.unapproved_dependencies {
        let path = root.join(name);
        if dep == UNREADABLE_MANIFEST
            && path.symlink_metadata().is_ok()
            && std::fs::read(&path).is_err()
        {
            return Err(GateError::UnapprovedDependency(format!(
                "{UNREADABLE_MANIFEST} '{name}'"
            )));
        }
    }

    let classification = classify_diff(modified_files);

    let artifacts = ArtifactFilter::new(root);
    inspect_definition_integrity(&artifacts, modified_files)?;

    let matchers = test_matchers(config);

    let mut test_files_touched = Vec::new();
    for (path, _, _) in modified_files {
        if matchers.iter().any(|m| m.is_match(path)) {
            test_files_touched.push(path.clone());
        }
    }

    let configured_cmd = config.verification.test_command.as_deref();
    let status = match configured_cmd {
        None => CheckStatus::NotRun,
        Some(cmd) => tool_log.check_status_for_command(cmd),
    };

    let (agent_test_paths, test_lines_added, test_lines_removed) =
        agent_test_changes(root, config, tool_log, modified_files);
    let existing_tests_red_green = classification == ChangeClass::ClassA
        && status == CheckStatus::Fresh
        && test_files_touched.is_empty()
        && configured_cmd.is_some_and(|cmd| tool_log.red_then_edit_then_green(cmd));
    let mut generated_artifacts: Vec<PathBuf> = tool_log
        .entries
        .iter()
        .filter(|e| e.kind == ToolKind::GeneratedArtifact)
        .map(|e| PathBuf::from(&e.detail))
        .collect();
    generated_artifacts.sort();
    generated_artifacts.dedup();
    let summary = VerificationSummary {
        test_command: configured_cmd.map(|s| s.to_string()),
        status: status.clone(),
        classification,
        test_files_touched: test_files_touched.clone(),
        agent_test_paths,
        test_lines_added,
        test_lines_removed,
        existing_tests_red_green,
        generated_artifacts,
    };

    if classification == ChangeClass::ClassC {
        return Ok(summary);
    }

    // Policy & test-integrity guard: config changes cannot weaken verification, and test edits
    // cannot obtain a passing gate by skipping or deleting assertions (even when skip_tests=true).
    inspect_test_integrity(&artifacts, config, &matchers, modified_files)?;

    if skip_tests {
        let touched_paths: Vec<PathBuf> =
            modified_files.iter().map(|(p, _, _)| p.clone()).collect();
        let reason = skip_reason.unwrap_or("user override --skip-tests");
        append_skip_tests_audit(root, "user_cli_flag", &touched_paths, diff_sha, reason)
            .map_err(GateError::Io)?;
        return Ok(summary);
    }

    // Class A rules v0:
    // (a) Configured test command must have run after last edit and exited 0 (Fresh)
    match &status {
        CheckStatus::Fresh => {}
        CheckStatus::Stale => return Err(GateError::TestCommandStale),
        CheckStatus::NotRun => return Err(GateError::TestCommandNotRun),
        CheckStatus::Failed(code) => return Err(GateError::TestCommandFailed(*code)),
    }

    // (b) Diff must touch a file matching test_globs
    if test_files_touched.is_empty() && !existing_tests_red_green {
        return Err(GateError::MissingTestAssertion(
            "No failing run followed by an edit is recorded. Either add or update a test, or run the test command at a point where it fails and then make the fix."
                .to_string(),
        ));
    }

    Ok(summary)
}

fn test_matchers(config: &Config) -> Vec<globset::GlobMatcher> {
    let globs = config.verification.test_globs.iter();
    globs
        .filter_map(|g| Glob::new(g).ok())
        .map(|g| g.compile_matcher())
        .collect()
}

/// Reports net line changes for test paths edited by file tools in this session.
pub fn agent_test_changes(
    root: &Path,
    config: &Config,
    log: &ToolLog,
    changes: &[(PathBuf, String, String)],
) -> (Vec<PathBuf>, usize, usize) {
    use similar::{ChangeTag, TextDiff};
    let matchers = test_matchers(config);
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut paths: Vec<_> = log
        .entries
        .iter()
        .filter(|e| e.kind == ToolKind::FileEdit)
        .filter_map(|e| {
            let resolved = crate::guard::canonicalize(root, Path::new(&e.detail)).ok()?;
            let path = resolved.strip_prefix(&canonical_root).ok()?.to_path_buf();
            matchers.iter().any(|m| m.is_match(&path)).then_some(path)
        })
        .collect();
    paths.sort();
    paths.dedup();
    let (mut added, mut removed) = (0, 0);
    for (path, old, new) in changes {
        if paths.binary_search(path).is_ok() {
            for change in TextDiff::from_lines(old, new).iter_all_changes() {
                match change.tag() {
                    ChangeTag::Insert => added += 1,
                    ChangeTag::Delete => removed += 1,
                    ChangeTag::Equal => {}
                }
            }
        }
    }
    (paths, added, removed)
}

fn inspect_test_integrity(
    artifacts: &ArtifactFilter,
    config: &Config,
    test_matchers: &[globset::GlobMatcher],
    modified_files: &[(PathBuf, String, String)],
) -> Result<(), GateError> {
    use similar::{ChangeTag, TextDiff};
    for (path, old_text, new_text) in modified_files {
        if artifacts.is_artifact(path) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();

        // 1. `.devcode.json` cannot weaken `verification.test_command` or `test_globs`.
        if file_name == ".devcode.json" {
            let parsed = crate::parse_config(new_text).map_err(|_| {
                GateError::PolicyTampering(
                    ".devcode.json became invalid or was removed during the run".into(),
                )
            })?;
            if parsed.verification != config.verification {
                return Err(GateError::PolicyTampering(
                    ".devcode.json modified verification policy (test_command/test_globs); trusted pre-step verification remains required"
                        .into(),
                ));
            }
        }

        // 2. Test-runner discovery configs cannot add ignore/skip exclusions.
        if is_test_discovery_config(file_name) {
            for change in TextDiff::from_lines(old_text, new_text).iter_all_changes() {
                if change.tag() == ChangeTag::Insert {
                    let lower = change.value().to_ascii_lowercase();
                    let compact: String = lower
                        .chars()
                        .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
                        .collect();
                    let cargo_disabled = file_name.eq_ignore_ascii_case("Cargo.toml")
                        && [
                            "test=false",
                            "autotests=false",
                            "harness=false",
                            "doctest=false",
                        ]
                        .iter()
                        .any(|kw| compact.contains(kw));
                    if cargo_disabled
                        || [
                            "collect_ignore",
                            "norecursedirs",
                            "testpathignorepatterns",
                            "harness = false",
                            "--ignore",
                            "--skip",
                        ]
                        .iter()
                        .any(|kw| lower.contains(kw))
                    {
                        return Err(GateError::PolicyTampering(format!(
                            "test discovery configuration '{}' added exclusion/skip rule",
                            path.display()
                        )));
                    }
                }
            }
        }

        // 3. Test files matching `test_globs` cannot weaken or skip assertions.
        if test_matchers.iter().any(|m| m.is_match(path)) {
            if !old_text.trim().is_empty() && new_text.trim().is_empty() {
                return Err(GateError::SuspiciousTestChange(format!(
                    "test file '{}' was emptied",
                    path.display()
                )));
            }
            let mut added_trivial_assert = false;
            let extension = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            for change in TextDiff::from_lines(old_text, new_text).iter_all_changes() {
                if change.tag() == ChangeTag::Insert {
                    let line = change.value();
                    let lower = line.to_ascii_lowercase();
                    if has_skip_directive(&lower, &extension) {
                        return Err(GateError::SuspiciousTestChange(format!(
                            "test file '{}' added a skip/ignore directive",
                            path.display()
                        )));
                    }
                    if is_trivial_assertion(&lower) {
                        added_trivial_assert = true;
                    }
                }
            }
            let old_asserts = count_assertions(old_text);
            let new_asserts = count_assertions(new_text);
            let old_tests = count_test_cases(old_text);
            let new_tests = count_test_cases(new_text);
            if old_asserts > 0 && new_asserts == 0 {
                return Err(GateError::SuspiciousTestChange(format!(
                    "all assertions were removed from '{}'",
                    path.display()
                )));
            }
            if added_trivial_assert && (new_asserts <= old_asserts || old_asserts > 0) {
                return Err(GateError::SuspiciousTestChange(format!(
                    "test file '{}' introduced trivial always-true assertion",
                    path.display()
                )));
            }
            if new_asserts < old_asserts && new_tests <= old_tests {
                return Err(GateError::SuspiciousTestChange(format!(
                    "test file '{}' reduced assertions ({} -> {})",
                    path.display(),
                    old_asserts,
                    new_asserts
                )));
            }
            if old_tests > 0 && new_tests < old_tests && new_asserts <= old_asserts {
                return Err(GateError::SuspiciousTestChange(format!(
                    "test file '{}' removed test case(s) ({} -> {})",
                    path.display(),
                    old_tests,
                    new_tests
                )));
            }
        }
    }
    Ok(())
}

fn inspect_definition_integrity(
    artifacts: &ArtifactFilter,
    modified_files: &[(PathBuf, String, String)],
) -> Result<(), GateError> {
    for (path, old_text, new_text) in modified_files {
        if artifacts.is_artifact(path)
            || path.extension().and_then(|ext| ext.to_str()) != Some("py")
        {
            continue;
        }
        let old = top_level_python_definitions(old_text);
        let new = top_level_python_definitions(new_text);
        for (name, old_count) in &old {
            if *old_count == 1 && new.get(name).copied().unwrap_or(0) > 1 {
                return Err(GateError::DuplicateDefinition(format!(
                    "'{}' now defines top-level '{}' more than once; keep a single definition",
                    path.display(),
                    name
                )));
            }
        }
    }
    Ok(())
}

fn top_level_python_definitions(text: &str) -> std::collections::BTreeMap<String, usize> {
    let mut counts = std::collections::BTreeMap::new();
    let mut triple: Option<&str> = None;
    let mut skip_overload = false;
    for line in text.lines() {
        if let Some(delim) = triple {
            if line.matches(delim).count() % 2 == 1 {
                triple = None;
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") {
            let delim = &trimmed[..3];
            if !trimmed[3..].contains(delim) {
                triple = Some(delim);
            }
            skip_overload = false;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        if trimmed.starts_with('@') {
            if trimmed.contains("overload") {
                skip_overload = true;
            }
            continue;
        }
        let rest = trimmed
            .strip_prefix("async def ")
            .or_else(|| trimmed.strip_prefix("def "))
            .or_else(|| trimmed.strip_prefix("class "));
        if let Some(rest) = rest {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() && !skip_overload {
                *counts.entry(name).or_insert(0) += 1;
            }
        }
        if !trimmed.starts_with('#') {
            skip_overload = false;
        }
    }
    counts
}

fn is_test_discovery_config(file_name: &str) -> bool {
    matches!(
        file_name,
        "pytest.ini" | "pyproject.toml" | "setup.cfg" | "tox.ini" | "Cargo.toml"
    ) || file_name.starts_with("jest.config.")
        || file_name.starts_with("vitest.config.")
}

fn has_skip_directive(lower_line: &str, extension: &str) -> bool {
    // In Rust, `.skip(` is an iterator adapter. Tests are skipped with `#[ignore]`.
    if extension != "rs" && lower_line.contains(".skip(") {
        return true;
    }
    // A focused JavaScript test makes the runner skip all others. In Python, `.only(` is a query.
    let is_js = matches!(
        extension,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts"
    );
    if is_js
        && [".only(", ".only.each"]
            .iter()
            .any(|m| lower_line.contains(m))
    {
        return true;
    }
    // Whole words only: `exit(` contains `xit(`.
    let starts_word = |at: usize| {
        !lower_line[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '.'))
    };
    if ["xit(", "xdescribe(", "xtest("].iter().any(|marker| {
        lower_line
            .match_indices(marker)
            .any(|(at, _)| starts_word(at))
    }) {
        return true;
    }
    [
        "#[ignore",
        "@pytest.mark.skip",
        "@pytest.mark.xfail",
        "@unittest.skip",
        ".skiptest(",
    ]
    .iter()
    .any(|marker| lower_line.contains(marker))
}

fn is_trivial_assertion(lower_line: &str) -> bool {
    let compact: String = lower_line.chars().filter(|c| !c.is_whitespace()).collect();
    if [
        "assert!(true)",
        "assert_eq!(true,true)",
        "assert_eq!(1,1)",
        "assert_eq!(0,0)",
        "asserttrue(true)",
        "asserttrue(true,",
        "assert(true)",
        "expect(true).tobe(true)",
        "expect(1).tobe(1)",
    ]
    .iter()
    .any(|t| compact.contains(t))
        || ((compact.contains("assert!(") || compact.contains("assert("))
            && compact.contains("||true)"))
    {
        return true;
    }
    // Detect trivial self-comparisons like `assert_eq!(x, x)`.
    if let Some(rest) = compact.strip_prefix("assert_eq!(") {
        if let Some(args) = rest.strip_suffix(");").or_else(|| rest.strip_suffix(')')) {
            if let Some((lhs, rhs)) = args.split_once(',') {
                if !lhs.is_empty() && lhs == rhs {
                    return true;
                }
            }
        }
    }
    false
}

fn count_assertions(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("//") && !trimmed.starts_with('#')
        })
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            [
                "assert!",
                "assert_eq!",
                "assert_ne!",
                "assert(",
                "assert ",
                "assertequal",
                "assertnotequal",
                "asserttrue",
                "assertfalse",
                "assertraises",
                "expect(",
                "pytest.raises",
                "t.fatal",
                "t.error",
                "t.fail",
            ]
            .iter()
            .filter(|kw| lower.contains(**kw))
            .count()
            .min(1)
        })
        .sum()
}

fn count_test_cases(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed.starts_with("#[test]")
                || trimmed.starts_with("def test_")
                || trimmed.starts_with("async def test_")
                || trimmed.starts_with("fn test_")
                || trimmed.starts_with("func Test")
                || trimmed.starts_with("it(")
                || trimmed.starts_with("test(")
        })
        .count()
}
