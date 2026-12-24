use crate::agent::{CancelToken, Tool};
use crate::guard::canonicalize;
use crate::tools::cap::{is_binary_content, truncate_output, TOOL_OUTPUT_CAP};
use crate::tools::ToolError;
use ignore::{WalkBuilder, WalkState};
use regex::Regex;
use serde::Deserialize;
use std::cmp::Ordering as CmpOrdering;
use std::collections::BinaryHeap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

pub const DEFAULT_MAX_GREP_RESULTS: usize = 100;
const MAX_GREP_CANDIDATES: usize = 4_000;
const SEARCH_THREADS: usize = 4;

struct RankedMatch {
    score: i32,
    rel_path: PathBuf,
    line_num: usize,
    line: String,
}

/// Heap wrapper that treats the worst-ranked match as the maximum, so a bounded heap keeps the
/// best-ranked candidates independently of worker scheduling.
struct HeapMatch(RankedMatch);

impl PartialEq for HeapMatch {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == CmpOrdering::Equal
    }
}

impl Eq for HeapMatch {}

impl PartialOrd for HeapMatch {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapMatch {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other
            .0
            .score
            .cmp(&self.0.score)
            .then_with(|| self.0.rel_path.cmp(&other.0.rel_path))
            .then_with(|| self.0.line_num.cmp(&other.0.line_num))
    }
}

fn match_is_better(candidate: &RankedMatch, incumbent: &RankedMatch) -> bool {
    candidate.score > incumbent.score
        || (candidate.score == incumbent.score
            && (candidate.rel_path < incumbent.rel_path
                || (candidate.rel_path == incumbent.rel_path
                    && candidate.line_num < incumbent.line_num)))
}

struct TopK {
    heap: BinaryHeap<HeapMatch>,
    overflowed: bool,
}

impl TopK {
    fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            overflowed: false,
        }
    }

    fn push(&mut self, candidate: RankedMatch) {
        if self.heap.len() < MAX_GREP_CANDIDATES {
            self.heap.push(HeapMatch(candidate));
            return;
        }
        self.overflowed = true;
        if self
            .heap
            .peek()
            .is_some_and(|worst| match_is_better(&candidate, &worst.0))
        {
            self.heap.pop();
            self.heap.push(HeapMatch(candidate));
        }
    }

    fn clear(&mut self) {
        self.heap.clear();
        self.overflowed = false;
    }

    fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    fn overflowed(&self) -> bool {
        self.overflowed
    }

    fn into_vec(self) -> Vec<RankedMatch> {
        self.heap.into_iter().map(|entry| entry.0).collect()
    }
}

fn cancel_requested(cancel: Option<&CancelToken>) -> bool {
    cancel.is_some_and(CancelToken::is_cancelled)
}

/// Validates that a walked entry is a regular file whose raw and canonical paths stay inside
/// `canonical_root` and outside `.devcode`/`.git`.
fn validate_walk_entry<'a>(
    entry: &'a ignore::DirEntry,
    root: &Path,
    canonical_root: &Path,
) -> Option<(&'a Path, &'a Path)> {
    if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
        return None;
    }
    let full_path = entry.path();
    let rel_path = full_path
        .strip_prefix(root)
        .or_else(|_| full_path.strip_prefix(canonical_root))
        .ok()?;
    let resolved = fs::canonicalize(full_path).ok()?;
    let resolved_rel = resolved.strip_prefix(canonical_root).ok()?;
    if rel_path
        .components()
        .chain(resolved_rel.components())
        .any(|c| {
            let s = c.as_os_str().to_string_lossy();
            s.eq_ignore_ascii_case(".devcode") || s == ".git"
        })
    {
        return None;
    }
    Some((full_path, rel_path))
}

/// Walks non-ignored, non-binary workspace files respecting `.gitignore` and `.devcode`/`.git` boundaries.
fn walk_workspace_files<F>(
    root: &Path,
    search_dir: &Path,
    cancel: Option<&CancelToken>,
    mut visit: F,
) where
    F: FnMut(&Path, &Path),
{
    let canonical_root = canonicalize(root, Path::new(".")).unwrap_or_else(|_| root.to_path_buf());
    let mut builder = WalkBuilder::new(search_dir);
    builder.hidden(false);
    builder.git_ignore(true);
    builder.git_global(true);
    builder.git_exclude(true);
    builder.require_git(false);

    for result in builder.build() {
        if cancel_requested(cancel) {
            break;
        }
        let Ok(entry) = result else {
            continue;
        };
        let Some((full_path, rel_path)) = validate_walk_entry(&entry, root, &canonical_root) else {
            continue;
        };
        visit(full_path, rel_path);
    }
}

fn is_test_or_fixture_path(rel_path: &Path) -> bool {
    let s = rel_path.to_string_lossy();
    rel_path.components().any(|c| {
        let comp = c.as_os_str().to_string_lossy();
        matches!(
            comp.as_ref(),
            "tests" | "test" | "__tests__" | "fixtures" | "benches" | "examples"
        )
    }) || s.ends_with("_test.rs")
        || s.ends_with(".test.ts")
        || s.ends_with(".test.js")
        || s.ends_with(".spec.ts")
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('#')
}

fn defines_symbol(trimmed: &str, symbol_hint: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "pub(crate) async fn ",
        "pub(crate) fn ",
        "pub async fn ",
        "pub fn ",
        "async fn ",
        "fn ",
        "pub(crate) struct ",
        "pub struct ",
        "struct ",
        "pub(crate) enum ",
        "pub enum ",
        "enum ",
        "pub(crate) trait ",
        "pub trait ",
        "trait ",
        "pub(crate) type ",
        "pub type ",
        "type ",
        "pub(crate) const ",
        "pub const ",
        "const ",
        "pub(crate) static ",
        "pub static ",
        "static ",
        "pub(crate) mod ",
        "pub mod ",
        "mod ",
        "macro_rules! ",
        "async def ",
        "def ",
        "export default class ",
        "export class ",
        "class ",
        "export async function ",
        "export function ",
        "async function ",
        "function ",
        "export interface ",
        "interface ",
        "export type ",
        "func ",
    ];
    for p in PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(p) {
            let rest = rest.trim_start();
            if symbol_hint.is_empty() {
                return true;
            }
            let ident = rest
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            return ident == symbol_hint;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("impl") {
        let rest = rest.trim_start();
        if !symbol_hint.is_empty() {
            let header = rest.split('{').next().unwrap_or(rest);
            return has_word_boundary(header, symbol_hint);
        }
        return rest.starts_with(' ') || rest.starts_with('<');
    }
    false
}

fn has_word_boundary(line: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = line[start..].find(needle) {
        let abs = start + pos;
        let before_ok = line[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        let after_ok = line[abs + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn score_match(rel_path: &Path, line: &str, query_hint: &str, scoped_tests: bool) -> i32 {
    let trimmed = line.trim_start();
    let mut score = 0i32;
    if defines_symbol(trimmed, query_hint) {
        score += 150;
    } else if defines_symbol(trimmed, "") {
        score += 20;
    }
    if !is_comment_line(trimmed) {
        score += 20;
    }
    if has_word_boundary(line, query_hint) {
        score += 15;
    }
    if !scoped_tests && !is_test_or_fixture_path(rel_path) {
        score += 30;
    }
    let depth = rel_path.components().count();
    score += 10i32.saturating_sub(depth as i32);
    score
}

/// Searches file contents for regex pattern, respecting .gitignore and checking workspace containment.
pub fn grep_search(
    root: &Path,
    pattern: &str,
    subpath: Option<&Path>,
    max_results: Option<usize>,
) -> Result<String, ToolError> {
    search_text(root, pattern, subpath, 0, max_results, None)
}

pub fn grep_search_paginated(
    root: &Path,
    pattern: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
) -> Result<String, ToolError> {
    search_text(root, pattern, subpath, offset, max_results, None)
}

fn search_text(
    root: &Path,
    pattern: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
    cancel: Option<&CancelToken>,
) -> Result<String, ToolError> {
    let trimmed = pattern.strip_prefix(r"\b").unwrap_or(pattern);
    let trimmed = trimmed.strip_suffix(r"\b").unwrap_or(trimmed);
    let hint = trimmed.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
    grep_ranked(
        root,
        pattern,
        hint,
        subpath,
        offset,
        max_results,
        false,
        cancel,
    )
}

/// Lightweight JIT symbol-aware lookup prioritizing definitions before call sites/references.
pub fn grep_symbols(
    root: &Path,
    symbol: &str,
    subpath: Option<&Path>,
    max_results: Option<usize>,
) -> Result<String, ToolError> {
    search_symbols(root, symbol, subpath, 0, max_results, None)
}

pub fn grep_symbols_paginated(
    root: &Path,
    symbol: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
) -> Result<String, ToolError> {
    search_symbols(root, symbol, subpath, offset, max_results, None)
}

fn search_symbols(
    root: &Path,
    symbol: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
    cancel: Option<&CancelToken>,
) -> Result<String, ToolError> {
    let escaped = if symbol
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')
    {
        format!(r"\b{}\b", regex::escape(symbol))
    } else {
        symbol.to_owned()
    };
    let hint = symbol.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
    grep_ranked(
        root,
        &escaped,
        hint,
        subpath,
        offset,
        max_results,
        true,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn grep_ranked(
    root: &Path,
    pattern: &str,
    hint: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
    symbol_mode: bool,
    cancel: Option<&CancelToken>,
) -> Result<String, ToolError> {
    if cancel_requested(cancel) {
        return Err(ToolError::Execution("cancelled".into()));
    }
    let limit = max_results.unwrap_or(DEFAULT_MAX_GREP_RESULTS);
    let search_dir = match subpath {
        Some(p) => canonicalize(root, p)?,
        None => root.to_path_buf(),
    };
    let scoped_tests = subpath.is_some_and(is_test_or_fixture_path);

    let mut matches: Vec<RankedMatch> = Vec::new();
    let mut path_matches: Vec<RankedMatch> = Vec::new();
    let mut mt_matches: Vec<RankedMatch> = Vec::new();
    let mut hit_scan_cap = false;
    let skipped = AtomicUsize::new(0);
    let path_norm = (!symbol_mode && is_path_query(pattern)).then(|| normalize_path_query(pattern));
    let mt_terms = (!symbol_mode).then(|| multitoken_terms(pattern)).flatten();

    match Regex::new(pattern) {
        Ok(re) => {
            struct WorkerState {
                exact: TopK,
                path: TopK,
                mt: TopK,
            }
            impl WorkerState {
                fn new() -> Self {
                    Self {
                        exact: TopK::new(),
                        path: TopK::new(),
                        mt: TopK::new(),
                    }
                }

                fn has_activity(&self) -> bool {
                    !self.exact.is_empty()
                        || !self.path.is_empty()
                        || !self.mt.is_empty()
                        || self.exact.overflowed()
                        || self.path.overflowed()
                        || self.mt.overflowed()
                }
            }
            struct FlushOnDrop<'a> {
                local: Option<WorkerState>,
                collected: &'a Mutex<Vec<WorkerState>>,
            }
            impl Drop for FlushOnDrop<'_> {
                fn drop(&mut self) {
                    if let Some(state) = self.local.take() {
                        if state.has_activity() {
                            self.collected
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(state);
                        }
                    }
                }
            }

            let canonical_root =
                canonicalize(root, Path::new(".")).unwrap_or_else(|_| root.to_path_buf());
            let has_exact = AtomicBool::new(false);
            let collected = Mutex::new(Vec::<WorkerState>::new());
            let mut builder = WalkBuilder::new(&search_dir);
            builder
                .hidden(false)
                .git_ignore(true)
                .git_global(true)
                .git_exclude(true)
                .require_git(false)
                .threads(SEARCH_THREADS);

            builder.build_parallel().run(|| {
                let re = re.clone();
                let root = root.to_path_buf();
                let canonical_root = canonical_root.clone();
                let hint = hint.to_owned();
                let path_norm = path_norm.clone();
                let mt_terms = mt_terms.clone();
                let has_exact = &has_exact;
                let skipped = &skipped;
                let cancel = cancel.cloned();
                let mut guard = FlushOnDrop {
                    local: Some(WorkerState::new()),
                    collected: &collected,
                };

                Box::new(move |result| {
                    if cancel_requested(cancel.as_ref()) {
                        return WalkState::Quit;
                    }
                    let state = guard.local.as_mut().unwrap();
                    let Ok(entry) = result else {
                        return WalkState::Continue;
                    };
                    let Some((full_path, rel_path)) =
                        validate_walk_entry(&entry, &root, &canonical_root)
                    else {
                        return WalkState::Continue;
                    };
                    let exact_seen = has_exact.load(Ordering::Relaxed);
                    let path_score = if !exact_seen {
                        path_norm
                            .as_deref()
                            .and_then(|norm| score_path_candidate(rel_path, norm, scoped_tests))
                    } else {
                        None
                    };

                    let bytes = match super::read::read_bounded(full_path) {
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => {
                            skipped.fetch_add(1, Ordering::Relaxed);
                            return WalkState::Continue;
                        }
                        Err(_) => return WalkState::Continue,
                    };
                    if is_binary_content(&bytes) {
                        return WalkState::Continue;
                    }
                    let content = String::from_utf8_lossy(&bytes);

                    let mut matched_exact_in_file = false;
                    for (idx, line) in content.lines().enumerate() {
                        if idx & 0xFF == 0 && cancel_requested(cancel.as_ref()) {
                            return WalkState::Quit;
                        }
                        if re.is_match(line) {
                            matched_exact_in_file = true;
                            let mut score = score_match(rel_path, line, &hint, scoped_tests);
                            if symbol_mode && defines_symbol(line.trim_start(), &hint) {
                                score += 150;
                            }
                            state.exact.push(RankedMatch {
                                score,
                                rel_path: rel_path.to_path_buf(),
                                line_num: idx + 1,
                                line: line.to_owned(),
                            });
                        }
                    }

                    if matched_exact_in_file {
                        has_exact.store(true, Ordering::Relaxed);
                        state.path.clear();
                        state.mt.clear();
                        return WalkState::Continue;
                    }

                    if !exact_seen && !has_exact.load(Ordering::Relaxed) {
                        if let Some(score) = path_score {
                            let first_line = content
                                .lines()
                                .find(|l| !l.trim().is_empty())
                                .unwrap_or_default()
                                .to_owned();
                            state.path.push(RankedMatch {
                                score,
                                rel_path: rel_path.to_path_buf(),
                                line_num: 1,
                                line: first_line,
                            });
                        }
                        if state.path.is_empty() {
                            if let Some(terms) = mt_terms.as_deref() {
                                if collect_multitoken_in_file(
                                    rel_path,
                                    &content,
                                    terms,
                                    scoped_tests,
                                    cancel.as_ref(),
                                    &mut state.mt,
                                ) {
                                    return WalkState::Quit;
                                }
                            }
                        }
                    }
                    WalkState::Continue
                })
            });

            let mut exact_overflow = false;
            let mut path_overflow = false;
            let mut mt_overflow = false;
            for w in collected.into_inner().unwrap_or_else(|e| e.into_inner()) {
                exact_overflow |= w.exact.overflowed();
                path_overflow |= w.path.overflowed();
                mt_overflow |= w.mt.overflowed();
                matches.extend(w.exact.into_vec());
                if matches.is_empty() {
                    path_matches.extend(w.path.into_vec());
                    mt_matches.extend(w.mt.into_vec());
                }
            }
            if !matches.is_empty() {
                path_matches.clear();
                mt_matches.clear();
                hit_scan_cap = exact_overflow;
            } else if !path_matches.is_empty() {
                hit_scan_cap = path_overflow;
            } else if !mt_matches.is_empty() {
                hit_scan_cap = mt_overflow;
            }
        }
        Err(err) => {
            // H6a: allow Windows-separator path queries like `packages\api\src\store` only when
            // not in symbol mode and the query actually matches workspace paths.
            if let Some(norm) = path_norm.as_deref() {
                let (found, overflowed) =
                    path_fallback_matches(root, &search_dir, norm, scoped_tests, cancel);
                if cancel_requested(cancel) {
                    return Err(ToolError::Execution("cancelled".into()));
                }
                matches = found;
                hit_scan_cap = overflowed;
                if matches.is_empty() {
                    return Err(ToolError::Regex(err));
                }
            } else {
                return Err(ToolError::Regex(err));
            }
        }
    }

    if cancel_requested(cancel) {
        return Err(ToolError::Execution("cancelled".into()));
    }

    if matches.is_empty() {
        if !path_matches.is_empty() {
            matches = path_matches;
        } else if !mt_matches.is_empty() {
            matches = mt_matches;
        }
    }

    if matches.is_empty() {
        return Ok(with_skipped(
            "No matches found.".to_string(),
            skipped.load(Ordering::Relaxed),
        ));
    }

    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
            .then_with(|| a.line_num.cmp(&b.line_num))
    });
    if matches.len() > MAX_GREP_CANDIDATES {
        hit_scan_cap = true;
        matches.truncate(MAX_GREP_CANDIDATES);
    }

    let total = matches.len();
    if offset >= total {
        return Ok(with_skipped(
            format!("No matches at offset={offset} (total {total} matches)."),
            skipped.load(Ordering::Relaxed),
        ));
    }

    let cap_note = if hit_scan_cap {
        format!(" (scan cap of {MAX_GREP_CANDIDATES} reached; more matches may exist)")
    } else {
        String::new()
    };
    let mut output = String::new();
    for (shown, m) in matches.into_iter().skip(offset).enumerate() {
        if shown >= limit {
            let next = offset + shown;
            let footer = format!(
                "\n[Reached maximum results limit of {limit} (of {total}){cap_note}; pass offset={next} to paginate]\n"
            );
            if output.len() + footer.len() <= TOOL_OUTPUT_CAP {
                output.push_str(&footer);
            }
            return Ok(with_skipped(output, skipped.load(Ordering::Relaxed)));
        }
        let entry_line = format!(
            "{}:{}: {}\n",
            crate::platform::rel_display(&m.rel_path),
            m.line_num,
            m.line
        );
        let next = offset + shown;
        let footer = format!(
            "\n[output truncated after {shown} matches (of {total}){cap_note}; pass offset={next} to paginate]\n"
        );
        if output.len() + entry_line.len() + footer.len() > TOOL_OUTPUT_CAP {
            if shown == 0 {
                return Ok(with_skipped(
                    truncate_output(&entry_line, TOOL_OUTPUT_CAP),
                    skipped.load(Ordering::Relaxed),
                ));
            }
            output.push_str(&footer);
            return Ok(with_skipped(output, skipped.load(Ordering::Relaxed)));
        }
        output.push_str(&entry_line);
    }

    Ok(with_skipped(output, skipped.load(Ordering::Relaxed)))
}

fn with_skipped(output: String, skipped: usize) -> String {
    if skipped == 0 {
        output
    } else {
        truncate_output(
            &format!(
                "[Skipped {skipped} files over the {} byte read limit]\n{output}",
                super::read::MAX_READ_BYTES
            ),
            TOOL_OUTPUT_CAP,
        )
    }
}

/// Discovers direct forward imports/modules of `target` and reverse dependents in the workspace.
pub fn discover_dependencies(
    root: &Path,
    target: &Path,
    pattern_hint: Option<&str>,
) -> Result<String, ToolError> {
    discover_dependencies_cancellable(root, target, pattern_hint, None)
}

fn discover_dependencies_cancellable(
    root: &Path,
    target: &Path,
    pattern_hint: Option<&str>,
    cancel: Option<&CancelToken>,
) -> Result<String, ToolError> {
    if cancel_requested(cancel) {
        return Err(ToolError::Execution("cancelled".into()));
    }
    let canonical = canonicalize(root, target)?;
    let bytes = super::read::read_bounded(&canonical)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ToolError::NotFound(target.to_path_buf())
            } else {
                ToolError::Io(e)
            }
        })?
        .ok_or_else(|| {
            ToolError::Execution(format!(
                "file exceeds the {} byte read limit",
                super::read::MAX_READ_BYTES
            ))
        })?;
    if is_binary_content(&bytes) {
        return Err(ToolError::BinaryFile(target.to_path_buf()));
    }
    let rel_target = canonical
        .strip_prefix(canonicalize(root, Path::new(".")).unwrap_or_else(|_| root.to_path_buf()))
        .unwrap_or(target)
        .to_path_buf();
    let target_dir = rel_target.parent().unwrap_or_else(|| Path::new(""));
    let content = String::from_utf8_lossy(&bytes);

    let mut forward = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let t = line.trim();
        let is_import = t.starts_with("use ")
            || t.starts_with("pub use ")
            || t.starts_with("mod ")
            || t.starts_with("pub mod ")
            || t.starts_with("import ")
            || t.starts_with("from ")
            || t.contains("require(")
            || t.starts_with("#include ");
        if is_import {
            let resolved = resolve_local_import(root, target_dir, t);
            let suffix = resolved
                .map(|p| format!(" -> {}", crate::platform::rel_display(&p)))
                .unwrap_or_default();
            forward.push(format!("  L{}: {}{}", idx + 1, t, suffix));
            if forward.len() >= 40 {
                break;
            }
        }
    }

    let raw_stem = rel_target
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let stem = if matches!(raw_stem, "mod" | "index" | "__init__") {
        rel_target
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or(raw_stem)
            .to_owned()
    } else {
        raw_stem.to_owned()
    };
    let needle = pattern_hint
        .filter(|p| !p.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or(stem);
    let mut reverse = Vec::new();
    let mut skipped = 0;
    if !needle.is_empty() {
        let pat = format!(r"\b{}\b", regex::escape(&needle));
        if let Ok(re) = Regex::new(&pat) {
            walk_workspace_files(root, root, cancel, |full_path, rel_path| {
                if reverse.len() >= 40 || rel_path == rel_target {
                    return;
                }
                if cancel_requested(cancel) {
                    return;
                }
                let b = match super::read::read_bounded(full_path) {
                    Ok(Some(b)) => b,
                    Ok(None) => {
                        skipped += 1;
                        return;
                    }
                    Err(_) => return,
                };
                if is_binary_content(&b) {
                    return;
                }
                let txt = String::from_utf8_lossy(&b);
                for (idx, line) in txt.lines().enumerate() {
                    let t = line.trim();
                    let importish = t.starts_with("use ")
                        || t.starts_with("pub use ")
                        || t.starts_with("mod ")
                        || t.starts_with("import ")
                        || t.starts_with("from ")
                        || t.contains("require(")
                        || t.starts_with("#include ");
                    if importish && re.is_match(t) {
                        reverse.push(format!(
                            "  {}:{}: {}",
                            crate::platform::rel_display(rel_path),
                            idx + 1,
                            t
                        ));
                        break;
                    }
                }
            });
        }
    }
    if cancel_requested(cancel) {
        return Err(ToolError::Execution("cancelled".into()));
    }

    let mut out = format!(
        "Target: {}\nForward imports ({}):\n",
        crate::platform::rel_display(&rel_target),
        forward.len()
    );
    if forward.is_empty() {
        out.push_str("  (none)\n");
    } else {
        out.push_str(&forward.join("\n"));
        out.push('\n');
    }
    out.push_str(&format!("Reverse dependents ({}):\n", reverse.len()));
    if reverse.is_empty() {
        out.push_str("  (none)\n");
    } else {
        out.push_str(&reverse.join("\n"));
        out.push('\n');
    }
    Ok(with_skipped(
        truncate_output(&out, TOOL_OUTPUT_CAP),
        skipped,
    ))
}

fn resolve_local_import(root: &Path, target_dir: &Path, line: &str) -> Option<PathBuf> {
    if let Some(rest) = line
        .strip_prefix("mod ")
        .or_else(|| line.strip_prefix("pub mod "))
    {
        let name = rest.trim_end_matches(';').trim();
        for cand in [
            target_dir.join(format!("{name}.rs")),
            target_dir.join(name).join("mod.rs"),
        ] {
            if root.join(&cand).is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(pos) = line.find("crate::") {
        let tail = &line[pos + "crate::".len()..];
        let seg = tail
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next()
            .unwrap_or("");
        if !seg.is_empty() {
            for cand in [
                PathBuf::from(format!("src/{seg}.rs")),
                PathBuf::from(format!("src/{seg}/mod.rs")),
            ] {
                if root.join(&cand).is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

pub struct GrepTool {
    pub root: PathBuf,
}

#[derive(Deserialize)]
struct GrepArgs {
    pattern: String,
    path: Option<String>,
    offset: Option<usize>,
    max_results: Option<usize>,
    mode: Option<String>,
}

impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Ranked search; mode: text|symbol|deps"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "path": {"type": "string"},
                "offset": {"type": "integer"},
                "max_results": {"type": "integer"},
                "mode": {"type": "string", "enum": ["text", "symbol", "deps"]}
            },
            "required": ["pattern"]
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, String> {
        self.execute_classified(arguments)
            .map_err(|error| error.to_string())
    }

    fn execute_classified(&self, arguments: &str) -> Result<String, ToolError> {
        self.execute_classified_cancellable(arguments, None)
    }

    fn execute_classified_cancellable(
        &self,
        arguments: &str,
        cancel: Option<&CancelToken>,
    ) -> Result<String, ToolError> {
        let args: GrepArgs = serde_json::from_str(arguments).map_err(ToolError::Json)?;

        let sub = args.path.as_deref().map(Path::new);
        match args.mode.as_deref().unwrap_or("text") {
            "symbol" => search_symbols(
                &self.root,
                &args.pattern,
                sub,
                args.offset.unwrap_or(0),
                args.max_results,
                cancel,
            ),
            "deps" => {
                let target = sub.unwrap_or_else(|| Path::new(&args.pattern));
                discover_dependencies_cancellable(&self.root, target, Some(&args.pattern), cancel)
            }
            _ => search_text(
                &self.root,
                &args.pattern,
                sub,
                args.offset.unwrap_or(0),
                args.max_results,
                cancel,
            ),
        }
    }
}

/// True when `pattern` looks like a relative/partial file path (contains `/` or `\`, no whitespace
/// or regex metacharacters besides `.`, `-`, `_`).
fn is_path_query(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return false;
    }
    if !(trimmed.contains('/') || trimmed.contains('\\')) {
        return false;
    }
    trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '-' | '_'))
}

fn normalize_path_query(query: &str) -> String {
    query
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn score_path_candidate(rel_path: &Path, norm: &str, scoped_tests: bool) -> Option<i32> {
    if norm.is_empty() || norm == "." || norm == ".." {
        return None;
    }
    let rel_norm = rel_path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let stem_norm = rel_path
        .with_extension("")
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let mut score = if rel_norm == norm || stem_norm == norm {
        1000
    } else if rel_norm.ends_with(norm) || stem_norm.ends_with(norm) {
        800
    } else if rel_norm.contains(norm) || stem_norm.contains(norm) {
        400
    } else {
        return None;
    };
    if !scoped_tests && is_test_or_fixture_path(rel_path) {
        score -= 80;
    }
    Some(score)
}

fn path_fallback_matches(
    root: &Path,
    search_dir: &Path,
    norm: &str,
    scoped_tests: bool,
    cancel: Option<&CancelToken>,
) -> (Vec<RankedMatch>, bool) {
    let mut matches = TopK::new();
    walk_workspace_files(root, search_dir, cancel, |full_path, rel_path| {
        let Some(score) = score_path_candidate(rel_path, norm, scoped_tests) else {
            return;
        };
        let first_line = super::read::read_bounded(full_path)
            .ok()
            .flatten()
            .filter(|b| !is_binary_content(b))
            .and_then(|b| {
                String::from_utf8_lossy(&b)
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        matches.push(RankedMatch {
            score,
            rel_path: rel_path.to_path_buf(),
            line_num: 1,
            line: first_line,
        });
    });
    let overflowed = matches.overflowed();
    (matches.into_vec(), overflowed)
}

/// Extracts lowercase lexical tokens from a natural-language multi-token query.
/// Returns `None` if fewer than 2 tokens or if regex metacharacters are present.
fn multitoken_terms(pattern: &str) -> Option<Vec<String>> {
    if !pattern.contains(char::is_whitespace) {
        return None;
    }
    if pattern.chars().any(|c| {
        matches!(
            c,
            '|' | '(' | ')' | '[' | ']' | '{' | '}' | '*' | '+' | '?' | '^' | '$' | '\\'
        )
    }) {
        return None;
    }
    let mut terms = Vec::new();
    for raw in pattern.split_whitespace() {
        for tok in decompose_tokens(raw) {
            if tok.len() >= 3 && !terms.contains(&tok) {
                terms.push(tok);
            }
        }
    }
    (terms.len() >= 2).then_some(terms)
}

/// Decomposes camelCase, PascalCase, snake_case, and kebab-case identifiers into lowercase tokens.
fn decompose_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let is_boundary = c.is_ascii_uppercase()
            && !cur.is_empty()
            && (chars
                .get(i.wrapping_sub(1))
                .is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                || chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase()));
        if is_boundary {
            tokens.push(std::mem::take(&mut cur));
        }
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn collect_multitoken_in_file(
    rel_path: &Path,
    content: &str,
    terms: &[String],
    scoped_tests: bool,
    cancel: Option<&CancelToken>,
    matches: &mut TopK,
) -> bool {
    // Cheap ASCII/UTF-8 substring precheck avoids tokenizing lines with zero matching terms.
    let mut path_tokens_opt: Option<Vec<String>> = None;
    for (idx, line) in content.lines().enumerate() {
        if idx & 0xFF == 0 && cancel_requested(cancel) {
            return true;
        }
        let line_lower = line.to_ascii_lowercase();
        if !terms.iter().any(|t| line_lower.contains(t.as_str())) {
            continue;
        }
        let line_tokens = decompose_tokens(line);
        let path_tokens =
            path_tokens_opt.get_or_insert_with(|| decompose_tokens(&rel_path.to_string_lossy()));
        let mut exact_hits = 0usize;
        let mut path_hits = 0usize;
        let mut partial_hits = 0usize;
        for t in terms {
            if line_tokens.iter().any(|lt| lt == t) {
                exact_hits += 1;
            } else if path_tokens.iter().any(|pt| pt == t) {
                path_hits += 1;
            } else if t.len() >= 4 && line_tokens.iter().any(|lt| lt.contains(t.as_str())) {
                partial_hits += 1;
            }
        }
        // Require at least 2 distinct query terms matched (and at least 1 exact line token)
        // so negative / unrelated multi-word queries return no matches.
        let distinct = exact_hits + path_hits + partial_hits;
        if exact_hits == 0 || distinct < 2 {
            continue;
        }
        let mut score =
            (exact_hits as i32) * 40 + (path_hits as i32) * 25 + (partial_hits as i32) * 10;
        if distinct == terms.len() {
            score += 120;
        }
        let trimmed = line.trim_start();
        if defines_symbol(trimmed, "")
            || trimmed.starts_with("pub fn ")
            || trimmed.starts_with("fn ")
            || trimmed.starts_with("def ")
            || trimmed.starts_with("func ")
            || trimmed.starts_with("export function ")
        {
            score += 80;
        }
        if is_comment_line(trimmed) {
            score -= 25;
        }
        if !scoped_tests && is_test_or_fixture_path(rel_path) {
            score -= 60;
        }
        matches.push(RankedMatch {
            score,
            rel_path: rel_path.to_path_buf(),
            line_num: idx + 1,
            line: line.to_owned(),
        });
    }
    false
}
