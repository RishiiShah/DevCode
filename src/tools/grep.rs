use crate::agent::Tool;
use crate::guard::canonicalize;
use crate::tools::cap::{is_binary_content, truncate_output, TOOL_OUTPUT_CAP};
use crate::tools::ToolError;
use ignore::WalkBuilder;
use regex::Regex;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_GREP_RESULTS: usize = 100;
const MAX_GREP_CANDIDATES: usize = 4_000;

struct RankedMatch {
    score: i32,
    rel_path: PathBuf,
    line_num: usize,
    line: String,
}

/// Walks non-ignored, non-binary workspace files respecting `.gitignore` and `.devcode`/`.git` boundaries.
fn walk_workspace_files<F>(root: &Path, search_dir: &Path, mut visit: F)
where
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
        let Ok(entry) = result else {
            continue;
        };
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let full_path = entry.path();
        let Ok(rel_path) = full_path
            .strip_prefix(root)
            .or_else(|_| full_path.strip_prefix(&canonical_root))
        else {
            continue;
        };
        if rel_path.components().any(|c| {
            let s = c.as_os_str().to_string_lossy();
            s.eq_ignore_ascii_case(".devcode") || s == ".git"
        }) {
            continue;
        }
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
    grep_search_paginated(root, pattern, subpath, 0, max_results)
}

pub fn grep_search_paginated(
    root: &Path,
    pattern: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
) -> Result<String, ToolError> {
    let trimmed = pattern.strip_prefix(r"\b").unwrap_or(pattern);
    let trimmed = trimmed.strip_suffix(r"\b").unwrap_or(trimmed);
    let hint = trimmed.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
    grep_ranked(root, pattern, hint, subpath, offset, max_results, false)
}

/// Lightweight JIT symbol-aware lookup prioritizing definitions before call sites/references.
pub fn grep_symbols(
    root: &Path,
    symbol: &str,
    subpath: Option<&Path>,
    max_results: Option<usize>,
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
    grep_ranked(root, &escaped, hint, subpath, 0, max_results, true)
}

fn grep_ranked(
    root: &Path,
    pattern: &str,
    hint: &str,
    subpath: Option<&Path>,
    offset: usize,
    max_results: Option<usize>,
    symbol_mode: bool,
) -> Result<String, ToolError> {
    let re = Regex::new(pattern).map_err(ToolError::Regex)?;
    let limit = max_results.unwrap_or(DEFAULT_MAX_GREP_RESULTS);
    let search_dir = match subpath {
        Some(p) => canonicalize(root, p)?,
        None => root.to_path_buf(),
    };
    let scoped_tests = subpath.is_some_and(is_test_or_fixture_path);

    let mut matches: Vec<RankedMatch> = Vec::new();
    let mut hit_scan_cap = false;

    walk_workspace_files(root, &search_dir, |full_path, rel_path| {
        if hit_scan_cap {
            return;
        }
        let Ok(bytes) = fs::read(full_path) else {
            return;
        };
        if is_binary_content(&bytes) {
            return;
        }
        let content = String::from_utf8_lossy(&bytes);
        for (idx, line) in content.lines().enumerate() {
            if re.is_match(line) {
                let mut score = score_match(rel_path, line, hint, scoped_tests);
                if symbol_mode && defines_symbol(line.trim_start(), hint) {
                    score += 150;
                }
                matches.push(RankedMatch {
                    score,
                    rel_path: rel_path.to_path_buf(),
                    line_num: idx + 1,
                    line: line.to_owned(),
                });
                if matches.len() >= MAX_GREP_CANDIDATES {
                    hit_scan_cap = true;
                    break;
                }
            }
        }
    });

    if matches.is_empty() {
        return Ok("No matches found.".to_string());
    }

    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
            .then_with(|| a.line_num.cmp(&b.line_num))
    });

    let total = matches.len();
    if offset >= total {
        return Ok(format!(
            "No matches at offset={offset} (total {total} matches)."
        ));
    }

    let mut output = String::new();
    for (shown, m) in matches.into_iter().skip(offset).enumerate() {
        if shown >= limit {
            let next = offset + shown;
            let footer = format!(
                "\n[Reached maximum results limit of {limit} (of {total}); pass offset={next} to paginate]\n"
            );
            if output.len() + footer.len() <= TOOL_OUTPUT_CAP {
                output.push_str(&footer);
            }
            return Ok(output);
        }
        let entry_line = format!(
            "{}:{}: {}\n",
            crate::platform::rel_display(&m.rel_path),
            m.line_num,
            m.line
        );
        let next = offset + shown;
        let footer = format!(
            "\n[output truncated after {shown} matches (of {total}); pass offset={next} to paginate]\n"
        );
        if output.len() + entry_line.len() + footer.len() > TOOL_OUTPUT_CAP {
            if shown == 0 {
                return Ok(truncate_output(&entry_line, TOOL_OUTPUT_CAP));
            }
            output.push_str(&footer);
            return Ok(output);
        }
        output.push_str(&entry_line);
    }

    Ok(output)
}

/// Discovers direct forward imports/modules of `target` and reverse dependents in the workspace.
pub fn discover_dependencies(
    root: &Path,
    target: &Path,
    pattern_hint: Option<&str>,
) -> Result<String, ToolError> {
    let canonical = canonicalize(root, target)?;
    let bytes = fs::read(&canonical).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ToolError::NotFound(target.to_path_buf())
        } else {
            ToolError::Io(e)
        }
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
    if !needle.is_empty() {
        let pat = format!(r"\b{}\b", regex::escape(&needle));
        if let Ok(re) = Regex::new(&pat) {
            walk_workspace_files(root, root, |full_path, rel_path| {
                if reverse.len() >= 40 || rel_path == rel_target {
                    return;
                }
                let Ok(b) = fs::read(full_path) else {
                    return;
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
    Ok(truncate_output(&out, TOOL_OUTPUT_CAP))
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
        "Ranked search in workspace files; mode supports text (default), symbol, or deps"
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
        let args: GrepArgs = serde_json::from_str(arguments).map_err(ToolError::Json)?;

        let sub = args.path.as_deref().map(Path::new);
        match args.mode.as_deref().unwrap_or("text") {
            "symbol" => grep_symbols(&self.root, &args.pattern, sub, args.max_results),
            "deps" => {
                let target = sub.unwrap_or_else(|| Path::new(&args.pattern));
                discover_dependencies(&self.root, target, Some(&args.pattern))
            }
            _ => grep_search_paginated(
                &self.root,
                &args.pattern,
                sub,
                args.offset.unwrap_or(0),
                args.max_results,
            ),
        }
    }
}
