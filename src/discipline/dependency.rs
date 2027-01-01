use similar::{ChangeTag, TextDiff};
use std::io::{BufRead, Write};
use std::path::Path;

/// True for dependency manifests: Cargo.toml, package.json, pyproject.toml, go.mod, requirements*.txt.
pub fn is_dependency_manifest(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    matches!(
        name.as_str(),
        "cargo.toml" | "package.json" | "pyproject.toml" | "go.mod"
    ) || (name.starts_with("requirements") && name.ends_with(".txt"))
}

/// The dependency entries that `new_content` has and `old_content` does not, as written.
pub fn added_dependencies(path: &Path, old_content: &str, new_content: &str) -> Vec<String> {
    if !is_dependency_manifest(path) {
        return Vec::new();
    }

    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if name == "package.json" {
        // Unreadable JSON cannot be shown to be free of additions.
        let Some(new) = package_json_dependencies(new_content) else {
            return vec!["unreadable JSON".into()];
        };
        let old = package_json_dependencies(old_content).unwrap_or_default();
        return new.into_iter().filter(|dep| !old.contains(dep)).collect();
    }
    if name == "pyproject.toml" {
        let old = pyproject_dependencies(old_content);
        return pyproject_dependencies(new_content)
            .into_iter()
            .filter(|dep| !old.contains(dep))
            .collect();
    }

    let diff = TextDiff::from_lines(old_content, new_content);
    let mut added_lines = Vec::new();

    for change in diff.iter_all_changes() {
        if change.tag() == ChangeTag::Insert {
            let line = change.value().trim();
            if !line.is_empty() && !line.starts_with('#') && !line.starts_with("//") {
                added_lines.push(line.to_string());
            }
        }
    }

    if added_lines.is_empty() {
        return added_lines;
    }

    let mut found = Vec::new();
    if name == "cargo.toml" {
        let mut in_dep_section = false;
        for line in new_content.lines() {
            let trimmed = line.trim();
            let header = trimmed.split('#').next().unwrap_or("").trim_end();
            if header.starts_with('[') && header.ends_with(']') {
                in_dep_section = header.contains("dependencies");
                continue;
            }
            if in_dep_section && trimmed.contains('=') && added_lines.iter().any(|al| al == trimmed)
            {
                found.push(trimmed.to_string());
            }
        }
        found
    } else if name == "go.mod" {
        let mut in_require_block = false;
        for line in new_content.lines() {
            let trimmed = line.trim();
            // Go accepts `require(` and any white space after the keyword.
            let required = trimmed.strip_prefix("require");
            if required.is_some_and(|rest| rest.trim_start().starts_with('(')) {
                in_require_block = true;
                continue;
            }
            if in_require_block {
                if trimmed == ")" {
                    in_require_block = false;
                } else if trimmed.contains('/') && added_lines.iter().any(|al| al == trimmed) {
                    found.push(trimmed.to_string());
                }
            } else if required.is_some_and(|rest| rest.starts_with(char::is_whitespace))
                && added_lines.iter().any(|al| al == trimmed)
            {
                found.push(trimmed.to_string());
            }
        }
        found
    } else {
        // requirements*.txt: any non-empty, non-comment added line is a dependency
        added_lines
    }
}

/// Section, name, and version of every dependency. None when the content is not JSON.
fn package_json_dependencies(content: &str) -> Option<Vec<String>> {
    if content.trim().is_empty() {
        return Some(Vec::new());
    }
    let json: serde_json::Value = serde_json::from_str(content).ok()?;
    Some(
        [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ]
        .iter()
        .filter_map(|section| Some((section, json.get(section)?.as_object()?)))
        .flat_map(|(section, deps)| {
            deps.iter()
                .map(move |(name, version)| format!("{section}/{name}@{version}"))
        })
        .collect(),
    )
}

/// Requirement strings from dependency arrays, plus `name = version` lines of dependency tables.
fn pyproject_dependencies(content: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_table = false;
    let mut in_array = false;
    for line in content.lines().map(str::trim) {
        if in_array {
            in_array = !collect_strings(line, &mut found);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_table = line.contains("dependencies") || line.contains("dependency-groups");
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.starts_with('[') && (in_table || key.contains("dependencies")) {
            in_array = !collect_strings(value, &mut found);
        } else if in_table {
            found.push(line.to_string());
        } else if key.contains("dependencies") {
            collect_strings(value, &mut found);
        }
    }
    found
}

/// Adds the quoted strings of one line to `found`. Returns true when the array ends on the line.
fn collect_strings(line: &str, found: &mut Vec<String>) -> bool {
    let mut rest = line;
    while let Some(pos) = rest.find(['"', '\'', ']', '#']) {
        let mark = &rest[pos..=pos];
        rest = &rest[pos + 1..];
        match mark {
            "]" => return true,
            "#" => return false,
            quote => {
                let Some(end) = rest.find(quote) else {
                    return false;
                };
                found.push(rest[..end].to_string());
                rest = &rest[end + 1..];
            }
        }
    }
    false
}

pub fn prompt_dependency_addition<R: BufRead, W: Write>(
    path: &str,
    reader: &mut R,
    writer: &mut W,
    is_tty: bool,
) -> Result<Option<String>, std::io::Error> {
    if !is_tty {
        writeln!(writer, "Dependency addition to '{}' rejected: no TTY", path)?;
        return Ok(None);
    }

    write!(
        writer,
        "Dependency addition detected in '{}'. Enter justification to approve: ",
        path
    )?;
    writer.flush()?;

    let mut input = String::new();
    if reader.read_line(&mut input)? == 0 {
        return Ok(None);
    }

    let trimmed = input.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("n")
        || trimmed.eq_ignore_ascii_case("no")
        || trimmed.eq_ignore_ascii_case("reject")
    {
        return Ok(None);
    }

    Ok(Some(trimmed.to_string()))
}
