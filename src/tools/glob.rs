use crate::agent::Tool;
use crate::tools::cap::{truncate_output, TOOL_OUTPUT_CAP};
use crate::tools::ToolError;
use ignore::WalkBuilder;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Enumerates workspace files matching the glob pattern, respecting .gitignore.
pub fn glob_paths(root: &Path, pattern: &str) -> Result<Vec<PathBuf>, ToolError> {
    let glob = globset::Glob::new(pattern).map_err(|e| ToolError::Glob(e.to_string()))?;
    let matcher = glob.compile_matcher();

    let mut builder = WalkBuilder::new(root);
    builder.hidden(false);
    builder.git_ignore(true);
    builder.git_global(true);
    builder.git_exclude(true);
    builder.require_git(false);

    let mut matches = Vec::new();

    for result in builder.build() {
        let entry = match result {
            Ok(e) => e,
            Err(_) => continue,
        };

        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }

        let path = entry.path();
        let rel_path = match path.strip_prefix(root) {
            Ok(r) => r,
            Err(_) => continue,
        };

        if rel_path.as_os_str().is_empty() {
            continue;
        }

        // Exclude .devcode/ and .git/
        let is_excluded = rel_path.components().any(|c| {
            let s = c.as_os_str().to_string_lossy();
            s.eq_ignore_ascii_case(".devcode") || s == ".git"
        });
        if is_excluded {
            continue;
        }

        if matcher.is_match(rel_path) {
            matches.push(rel_path.to_path_buf());
        }
    }

    matches.sort();
    Ok(matches)
}

pub struct GlobTool {
    pub root: PathBuf,
}

#[derive(Deserialize)]
struct GlobArgs {
    pattern: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "Find files matching a glob pattern; supports offset/limit pagination"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"}
            },
            "required": ["pattern"]
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, String> {
        self.execute_classified(arguments)
            .map_err(|error| error.to_string())
    }

    fn execute_classified(&self, arguments: &str) -> Result<String, ToolError> {
        let args: GlobArgs = serde_json::from_str(arguments).map_err(ToolError::Json)?;

        let mut paths = glob_paths(&self.root, &args.pattern)?;
        if paths.is_empty() {
            return Ok("No files matched pattern.".to_string());
        }
        // Rank production source / shallow files ahead of deep test/fixture noise while
        // keeping same-depth entries deterministic.
        paths.sort_by(|a, b| {
            let a_noise = is_noise_path(a);
            let b_noise = is_noise_path(b);
            a_noise
                .cmp(&b_noise)
                .then_with(|| a.components().count().cmp(&b.components().count()))
                .then_with(|| a.cmp(b))
        });

        let total = paths.len();
        let offset = args.offset.unwrap_or(0);
        if offset >= total {
            return Ok(format!(
                "No matches at offset={offset} (total {total} matched files)."
            ));
        }
        let max_items = args.limit.unwrap_or(total);
        let mut out = String::new();
        let mut shown = 0usize;
        for p in paths.into_iter().skip(offset).take(max_items) {
            let line = format!("{}\n", crate::platform::rel_display(&p));
            let next = offset + shown + 1;
            let footer = format!(
                "\n[showing {}..{} of {total} files; pass offset={next} to paginate]",
                offset + 1,
                offset + shown
            );
            if out.len() + line.len() + footer.len() > TOOL_OUTPUT_CAP {
                if shown == 0 {
                    return Ok(truncate_output(&line, TOOL_OUTPUT_CAP));
                }
                out.push_str(&format!(
                    "\n[showing {}..{} of {total} files; pass offset={} to paginate]",
                    offset + 1,
                    offset + shown,
                    offset + shown
                ));
                return Ok(out);
            }
            out.push_str(&line);
            shown += 1;
        }
        let end = offset + shown;
        if end < total {
            let footer = format!(
                "\n[showing {}..{end} of {total} files; pass offset={end} to paginate]",
                offset + 1
            );
            if out.len() + footer.len() <= TOOL_OUTPUT_CAP {
                out.push_str(&footer);
            }
        }
        Ok(out)
    }
}

fn is_noise_path(path: &Path) -> bool {
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        matches!(
            s.as_ref(),
            "tests" | "test" | "__tests__" | "fixtures" | "examples" | "benches"
        )
    })
}
