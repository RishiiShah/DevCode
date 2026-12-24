/// Maximum single tool observation size (18 KB <= 6,000 tokens per PRD NFR-4).
pub const TOOL_OUTPUT_CAP: usize = 18_000;

/// Truncates string output beyond `cap` bytes, keeping head and tail with a truncation marker.
pub fn truncate_output(input: &str, cap: usize) -> String {
    if input.len() <= cap {
        return input.to_string();
    }

    let omitted = input.len().saturating_sub(cap);
    let marker = format!("\n... [output truncated: {} bytes omitted] ...\n", omitted);

    if marker.len() >= cap {
        return marker.chars().take(cap).collect();
    }

    let budget = cap - marker.len();
    let head_bytes = budget / 2;
    let tail_bytes = budget - head_bytes;

    let head_str = match input
        .char_indices()
        .take_while(|(idx, _)| *idx < head_bytes)
        .last()
    {
        Some((idx, c)) => &input[..idx + c.len_utf8()],
        None => "",
    };

    let tail_start = input.len().saturating_sub(tail_bytes);
    let tail_str = match input.char_indices().find(|(idx, _)| *idx >= tail_start) {
        Some((idx, _)) => &input[idx..],
        None => "",
    };

    let mut out = String::with_capacity(head_str.len() + marker.len() + tail_str.len());
    out.push_str(head_str);
    out.push_str(&marker);
    out.push_str(tail_str);
    out
}

/// Checks if a slice of bytes represents a binary file (contains null bytes).
pub fn is_binary_content(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8192);
    bytes[..check_len].contains(&0)
}

const MAX_SPILLOVER_BYTES: usize = 2 * 1024 * 1024;

fn valid_ref_id(ref_id: &str) -> bool {
    (16..=64).contains(&ref_id.len()) && ref_id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn spillover_path(root: &std::path::Path, ref_id: &str) -> std::path::PathBuf {
    crate::state::dir(root)
        .join("tool-outputs")
        .join(format!("{ref_id}.log"))
}

/// Saves full (already redacted) oversized tool output in workspace state and returns `(ref_id, total_lines)`.
pub fn save_tool_output(root: &std::path::Path, content: &str) -> Result<(String, usize), String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    let ref_id = digest[..16].to_owned();
    let path = spillover_path(root, &ref_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let stored = if content.len() > MAX_SPILLOVER_BYTES {
        let mut end = MAX_SPILLOVER_BYTES;
        while end > 0 && !content.is_char_boundary(end) {
            end -= 1;
        }
        &content[..end]
    } else {
        content
    };
    let lines = stored.lines().count().max(1);
    if !path.exists() {
        std::fs::write(&path, stored).map_err(|e| e.to_string())?;
    }
    Ok((ref_id, lines))
}

/// Reads 1-based inclusive line pages from a saved tool-output spillover reference, bounded by `TOOL_OUTPUT_CAP`.
pub fn read_tool_output_page(
    root: &std::path::Path,
    ref_id: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String, String> {
    if !valid_ref_id(ref_id) {
        return Err("invalid tool output ref_id".into());
    }
    let path = spillover_path(root, ref_id);
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read tool output ref '{ref_id}': {e}"))?;
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    if total == 0 {
        return Ok("(empty output)".into());
    }
    let start = start_line.unwrap_or(1).max(1);
    if start > total {
        return Err(format!(
            "start_line ({start}) exceeds total lines ({total})"
        ));
    }
    let end = end_line.unwrap_or(total).min(total);
    if start > end {
        return Err(format!("start_line ({start}) > end_line ({end})"));
    }
    Ok(format_line_page(&lines, start, end, total, |next, tot| {
        format!(
            "\n... [truncated at line {} of {tot}; call read_tool_output ref_id=\"{ref_id}\" start_line={next}] ...",
            next - 1
        )
    }))
}

/// Formats `lines[start..=end]` (`1`-based inclusive) within `TOOL_OUTPUT_CAP`, adding `footer(next_line, total)` when clipped.
pub(crate) fn format_line_page<F>(
    lines: &[&str],
    start: usize,
    end: usize,
    total: usize,
    footer: F,
) -> String
where
    F: Fn(usize, usize) -> String,
{
    let mut out = String::new();
    let mut last_included = start.saturating_sub(1);
    for idx in start..=end {
        let entry = format!("{:4} | {}\n", idx, lines[idx - 1]);
        let next = idx + 1;
        let suffix = if idx < end || end < total {
            footer(next, total)
        } else {
            String::new()
        };
        if out.len() + entry.len() + suffix.len() > TOOL_OUTPUT_CAP {
            if last_included < start {
                // Single enormous line: fall back to safe byte truncation with explicit notice.
                let notice = format!(
                    "\n[single line truncated; original line is {} bytes]",
                    entry.len()
                );
                let body_cap = TOOL_OUTPUT_CAP
                    .saturating_sub(suffix.len())
                    .saturating_sub(notice.len());
                let mut clipped = truncate_output(&entry, body_cap);
                if clipped.len() + notice.len() <= TOOL_OUTPUT_CAP {
                    clipped.push_str(&notice);
                }
                if clipped.len() + suffix.len() <= TOOL_OUTPUT_CAP {
                    clipped.push_str(&suffix);
                }
                return clipped;
            }
            out.push_str(&footer(last_included + 1, total));
            return out;
        }
        out.push_str(&entry);
        last_included = idx;
    }
    if end < total {
        let suffix = footer(end + 1, total);
        if out.len() + suffix.len() <= TOOL_OUTPUT_CAP {
            out.push_str(&suffix);
        }
    }
    out
}

/// Bounds any tool output to `cap` bytes and stores a safe spillover reference when truncated.
pub fn bound_tool_output_with_ref(
    root: Option<&std::path::Path>,
    output: &str,
    cap: usize,
) -> String {
    if output.len() <= cap {
        return output.to_owned();
    }
    let ref_note = if let Some(root) = root {
        match save_tool_output(root, output) {
            Ok((ref_id, lines)) => format!(
                "\n[full output ({} bytes, {lines} lines) saved; inspect via read_tool_output ref_id=\"{ref_id}\" start_line=1 end_line=200]",
                output.len()
            ),
            Err(_) => String::new(),
        }
    } else {
        String::new()
    };
    let head_cap = cap.saturating_sub(ref_note.len());
    if head_cap < 64 {
        if !ref_note.is_empty() && ref_note.len() <= cap {
            return ref_note.trim_start().to_owned();
        }
        return truncate_output(output, cap);
    }
    let mut bounded = truncate_output(output, head_cap);
    bounded.push_str(&ref_note);
    bounded
}

pub struct ReadToolOutputTool {
    pub root: std::path::PathBuf,
}

#[derive(serde::Deserialize)]
struct ReadToolOutputArgs {
    ref_id: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
}

impl crate::agent::Tool for ReadToolOutputTool {
    fn name(&self) -> &str {
        "read_tool_output"
    }

    fn description(&self) -> &str {
        "Read lines from truncated output ref_id"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "ref_id": {"type": "string"},
                "start_line": {"type": "integer"},
                "end_line": {"type": "integer"}
            },
            "required": ["ref_id"]
        })
    }

    fn execute(&self, arguments: &str) -> Result<String, String> {
        let args: ReadToolOutputArgs =
            serde_json::from_str(arguments).map_err(|e| format!("invalid arguments: {e}"))?;
        read_tool_output_page(&self.root, &args.ref_id, args.start_line, args.end_line)
    }
}
