use crate::agent::Tool;
use crate::guard::canonicalize;
use crate::tools::cap::{format_line_page, is_binary_content};
use crate::tools::ToolError;
use serde::Deserialize;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub(super) const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;

pub(super) fn read_bounded(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    if !fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    if meta.len() > MAX_READ_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_READ_BYTES).then_some(bytes))
}

/// Paths are canonicalized against root to prevent directory traversal.
/// Binary files are reported, not dumped. Per-call output cap is enforced.
pub fn read_file(
    root: &Path,
    path: &Path,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String, ToolError> {
    let canonical = canonicalize(root, path)?;

    let bytes = read_bounded(&canonical)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ToolError::NotFound(path.to_path_buf())
            } else {
                ToolError::Io(e)
            }
        })?
        .ok_or_else(|| {
            ToolError::Execution(format!(
                "file '{}' exceeds the {} byte read limit",
                path.display(),
                MAX_READ_BYTES
            ))
        })?;

    if is_binary_content(&bytes) {
        return Ok(format!(
            "[binary file: {} bytes, path: '{}']",
            bytes.len(),
            path.display()
        ));
    }

    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();

    let start = match start_line {
        Some(0) => 1,
        Some(s) => s,
        None => 1,
    };

    let end = match end_line {
        Some(e) => e.min(total_lines),
        None => total_lines,
    };

    if start > end && total_lines > 0 {
        return Err(ToolError::InvalidRange(format!(
            "start_line ({}) cannot be greater than end_line ({})",
            start, end
        )));
    }

    if total_lines == 0 || start > total_lines {
        return Ok(String::new());
    }

    Ok(format_line_page(
        &lines,
        start,
        end,
        total_lines,
        |next, tot| {
            format!(
                "\n... [output truncated at line {} of {tot}; call read_file with start_line={next}] ...",
                next - 1
            )
        },
    ))
}

pub struct ReadFileTool {
    pub root: PathBuf,
}

#[derive(Deserialize)]
struct ReadFileArgs {
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
}

impl Tool for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "Read file lines (1-based inclusive)"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "start_line": {"type": "integer"},
                "end_line": {"type": "integer"}
            },
            "required": ["path"]
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, String> {
        self.execute_classified(arguments)
            .map_err(|error| error.to_string())
    }

    fn execute_classified(&self, arguments: &str) -> Result<String, ToolError> {
        let args: ReadFileArgs = serde_json::from_str(arguments).map_err(ToolError::Json)?;

        read_file(
            &self.root,
            Path::new(&args.path),
            args.start_line,
            args.end_line,
        )
    }
}
