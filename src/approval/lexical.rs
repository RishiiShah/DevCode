use crate::guard::path::{canonicalize, enters_git_dir, is_devcode_path};
use std::cell::Cell;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum CommandCheck {
    Allowed,
    Ask(String),
    Denied(String),
}

/// Index of the line that ends a heredoc whose body starts at `from`. Without one, an earlier `<<`
/// may be no heredoc at all, so the caller keeps the lines as commands.
fn heredoc_end(lines: &[&str], from: usize, delim: &str, strip_tabs: bool) -> Option<usize> {
    (from..lines.len()).find(|&i| {
        let line = lines[i].trim_start_matches(|c| strip_tabs && c == '\t');
        line.trim_end() == delim
    })
}

/// Index after the `))` that closes the arithmetic `((` at `start`.
/// shortcut: reads one line, upgrade when a shift in multi-line arithmetic matters.
fn arithmetic_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0;
    for i in start..bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' if depth == 2 => return (bytes.get(i + 1) == Some(&b')')).then_some(i + 2),
            b')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Strips multiline heredoc bodies from shell scripts prior to lexical analysis.
fn strip_heredocs(script: &str) -> String {
    let lines: Vec<&str> = script.lines().collect();
    if lines.is_empty() {
        return script.to_string();
    }

    let mut kept_lines = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let (cleaned_cmd_line, heredocs) = extract_heredocs_from_line(line);
        kept_lines.push(cleaned_cmd_line);
        i += 1;

        for (delim, strip_tabs, _) in heredocs {
            if let Some(end) = heredoc_end(&lines, i, &delim, strip_tabs) {
                i = end + 1;
            }
        }
    }

    kept_lines.join("\n")
}

/// Returns the line without its heredocs, and the delimiter of each heredoc with two flags: tabs are
/// stripped, and the body is literal.
fn extract_heredocs_from_line(line: &str) -> (String, Vec<(String, bool, bool)>) {
    let mut cleaned = Vec::new();
    let mut heredocs = Vec::new();
    let bytes = line.as_bytes();
    let mut idx = 0;
    let mut quote_state: Option<u8> = None;
    let mut ansi_c = false;

    while idx < bytes.len() {
        let b = bytes[idx];
        if let Some(q) = quote_state {
            cleaned.push(b);
            if b == b'\\' && (q == b'"' || ansi_c) && idx + 1 < bytes.len() {
                idx += 1;
                cleaned.push(bytes[idx]);
            } else if b == q {
                quote_state = None;
            }
            idx += 1;
            continue;
        }

        if b == b'\\' {
            cleaned.extend(bytes[idx..].iter().take(2));
            idx += 2;
            continue;
        }

        if b == b'\'' || b == b'"' {
            quote_state = Some(b);
            ansi_c = b == b'\'' && cleaned.ends_with(b"$") && !cleaned.ends_with(b"\\$");
            cleaned.push(b);
            idx += 1;
            continue;
        }

        if b == b'#' {
            cleaned.extend_from_slice(&bytes[idx..]);
            break;
        }

        if bytes[idx..].starts_with(b"((") {
            if let Some(end) = arithmetic_end(bytes, idx) {
                cleaned.extend_from_slice(&bytes[idx..end]);
                idx = end;
                continue;
            }
        }

        if b == b'<' && idx + 1 < bytes.len() && bytes[idx + 1] == b'<' {
            if idx + 2 < bytes.len() && bytes[idx + 2] == b'<' {
                // <<< herestring in bash, keep as is
                cleaned.extend_from_slice(b"<<<");
                idx += 3;
                continue;
            }

            idx += 2;
            let mut strip_tabs = false;
            if idx < bytes.len() && bytes[idx] == b'-' {
                strip_tabs = true;
                idx += 1;
            }

            while idx < bytes.len() && (bytes[idx] == b' ' || bytes[idx] == b'\t') {
                idx += 1;
            }

            let mut delim = Vec::new();
            // A quote or a backslash in the delimiter makes the body literal text.
            let mut literal = false;
            if idx < bytes.len() && (bytes[idx] == b'\'' || bytes[idx] == b'"') {
                literal = true;
                let delim_quote = bytes[idx];
                idx += 1;
                while idx < bytes.len() && bytes[idx] != delim_quote {
                    delim.push(bytes[idx]);
                    idx += 1;
                }
                if idx < bytes.len() {
                    idx += 1;
                }
            } else {
                while idx < bytes.len() {
                    let mut c = bytes[idx];
                    if c == b' '
                        || c == b'\t'
                        || c == b';'
                        || c == b'|'
                        || c == b'&'
                        || c == b'>'
                        || c == b'<'
                        || c == b')'
                        || c == b'('
                    {
                        break;
                    }
                    let escaped = c == b'\\' && idx + 1 < bytes.len();
                    if escaped {
                        idx += 1;
                        c = bytes[idx];
                    }
                    if escaped || matches!(c, b'\'' | b'"') {
                        literal = true;
                    }
                    if escaped || !matches!(c, b'\'' | b'"') {
                        delim.push(c);
                    }
                    idx += 1;
                }
            }

            if !delim.is_empty() {
                heredocs.push((into_text(delim), strip_tabs, literal));
                cleaned.push(b' ');
            }
            continue;
        }

        cleaned.push(b);
        idx += 1;
    }

    (into_text(cleaned), heredocs)
}

/// The lexers split only at ASCII bytes, so each piece of a valid command is valid UTF-8.
fn into_text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

fn names_devcode_dir(path: &str) -> bool {
    path.replace('\\', "/")
        .split('/')
        .any(|c| c.eq_ignore_ascii_case(".devcode"))
}

/// Splits a path into its components and resolves `..` by name. A drive is `c`, as in `/c/`.
fn path_parts(base: &[String], path: &str) -> Vec<String> {
    let path = path.strip_prefix("//?/").unwrap_or(path);
    let absolute = path.starts_with('/') || path.get(1..3) == Some(":/");
    let mut parts = if absolute { Vec::new() } else { base.to_vec() };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part.trim_end_matches(':').to_string()),
        }
    }
    parts
}

/// True when `script` names DevCode's config directory `dir` or a path in it, also through `~`, a
/// variable, `..`, a glob, or an earlier `cd`. `script` is lowercase and has no quotes. With
/// `parents`, a directory that holds `dir` counts too, but not as the target of a `cd`.
fn names_config_dir(script: &str, root: &Path, dir: &Path, parents: bool) -> bool {
    let lower = |path: &str| path.replace('\\', "/").to_ascii_lowercase();
    let flat = script.replace(['{', '}'], "");
    let named = |path: &str| {
        flat.match_indices(path).any(|(i, _)| {
            !flat[i + path.len()..]
                .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    };
    if [
        ".config/devcode",
        "$xdg_config_home/devcode",
        "$appdata/devcode",
        "appdata/roaming/devcode",
    ]
    .into_iter()
    .any(named)
    {
        return true;
    }

    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"));
    let home = lower(&home.unwrap_or_default());
    let mut expanded = script.replace("${home}", &home).replace("$home", &home);
    for name in ["XDG_CONFIG_HOME", "APPDATA"] {
        if let Ok(value) = std::env::var(name) {
            let name = name.to_ascii_lowercase();
            expanded = expanded
                .replace(&format!("${{{name}}}"), &lower(&value))
                .replace(&format!("${name}"), &lower(&value));
        }
    }
    let root_parts = path_parts(&[], &lower(&root.to_string_lossy()));
    let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    [dir.to_path_buf(), canonical].into_iter().any(|dir| {
        let dir = lower(&dir.to_string_lossy());
        let dir_parts = path_parts(&root_parts, &dir);
        // Every workspace path would match a config directory that holds the workspace.
        if root_parts.starts_with(&dir_parts) {
            return false;
        }
        let mut cwd = root_parts.clone();
        let mut after_cd = false;
        named(&dir)
            || expanded
                .split(|c: char| c.is_whitespace() || ";|&<>()=`".contains(c))
                .filter(|word| !word.is_empty())
                .any(|word| {
                    let word = word.trim_start_matches('@');
                    let parts = match word.strip_prefix('~') {
                        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                            path_parts(&cwd, &format!("{home}{rest}"))
                        }
                        _ => path_parts(&cwd, word),
                    };
                    let changes_dir = after_cd && !word.starts_with('-');
                    let inside = (parts.len() >= dir_parts.len() || parents && !changes_dir)
                        && parts.iter().zip(&dir_parts).all(|(part, name)| {
                            part == name
                                || part.contains(['*', '?', '[', '{'])
                                    && globset::Glob::new(part)
                                        .is_ok_and(|g| g.compile_matcher().is_match(name))
                        });
                    if changes_dir {
                        cwd = parts;
                    }
                    after_cd = matches!(word, "cd" | "pushd") || after_cd && word.starts_with('-');
                    inside
                })
    })
}

/// True when a path component is `.git`, or a glob that the shell can expand to it.
fn is_git_dir(part: &str) -> bool {
    part.eq_ignore_ascii_case(".git")
        || part.starts_with('.')
            && part.contains(['*', '?', '['])
            && globset::Glob::new(part).is_ok_and(|g| g.compile_matcher().is_match(".git"))
}

/// Splits a `NAME=value` word.
fn assignment(word: &str) -> Option<(&str, &str)> {
    word.split_once('=').filter(|(name, _)| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// True when `word` holds a path to the hooks or the config of a Git directory.
fn names_git_hooks_or_config(word: &str) -> bool {
    word.to_ascii_lowercase()
        .split(|c: char| c.is_whitespace() || "=:'\"(),".contains(c))
        .any(|path| {
            // `repo.git` is a bare repository, and `w.git` writes a file in a `sed` script.
            path.split(['/', '\\'])
                .skip_while(|part| !part.ends_with(".git") && !is_git_dir(part))
                .skip(1)
                .any(|part| {
                    part.starts_with("config") || part == "hooks" || part.contains(['*', '?', '['])
                })
        })
}

/// True when `script` names the stored credentials or the config directory that holds them.
fn names_credentials(script: &str, root: &Path) -> bool {
    let unquoted: String = script
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    let lowered = unquoted.to_ascii_lowercase();
    let configured_path = crate::credentials::config_dir().is_ok_and(|dir| {
        let credential_path = dir.join("credentials.json");
        // A backslash is an escape in `sh` and a separator in a quoted Windows path.
        let slashed = script.replace(['"', '\''], "").replace('\\', "/");
        unquoted.contains(&*credential_path.to_string_lossy())
            || names_config_dir(&lowered, root, &dir, false)
            || names_config_dir(&slashed.to_ascii_lowercase(), root, &dir, false)
    });
    lowered.contains("devcode/credentials")
        || lowered.contains("devcode/oauth-")
        || unquoted.contains("DEVCODE_CONFIG_DIR")
        || configured_path
}

/// Joins the words of a search without its patterns, or of a Git commit without its message. Both
/// are text and not paths. Returns `None` for other commands and when the pattern is unclear.
fn without_text_args(words: &[String]) -> Option<String> {
    let mut text = Vec::new();
    let git = binary_name(words.first()?) == "git";
    let subcommand = git.then(|| git_subcommand(words)).flatten();
    if matches!(subcommand, Some("commit" | "tag" | "merge")) {
        for (i, word) in words.iter().enumerate().skip(1) {
            let short = word.starts_with('-') && !word.starts_with("--");
            if word.starts_with("-m") || word.starts_with("--message=") {
                text.push(i);
            }
            if short && word.ends_with('m') || word == "--message" {
                text.push(i + 1);
            }
        }
    } else if subcommand == Some("grep")
        || matches!(binary_name(&words[0]), "grep" | "egrep" | "fgrep" | "rg")
    {
        let start = 1 + words.iter().position(|w| git && w == "grep").unwrap_or(0);
        let end = words.iter().position(|w| w == "--").unwrap_or(words.len());
        let options = words.get(start..end)?;
        for (i, word) in (start..end).zip(options) {
            if text.last() == Some(&i) {
                continue;
            }
            // The first `e` or `f` of a cluster takes the rest of it, or the next word.
            let short = word.starts_with('-') && !word.starts_with("--");
            let flag = word.find(['e', 'f']).filter(|_| short);
            // With these options, the first plain word is a path and not the pattern.
            if matches!(word.as_str(), "--file" | "--files")
                || word.starts_with("--file=")
                || flag.is_some_and(|at| word[at..].starts_with('f'))
            {
                return None;
            }
            if word.starts_with("--regexp=") || flag.is_some_and(|at| at + 1 < word.len()) {
                text.push(i);
            } else if word == "--regexp" || flag.is_some() {
                text.push(i + 1);
            }
        }
        if text.is_empty() {
            // A flag that takes no value must not be here, or its path would pass as the pattern.
            let both = [
                "-A",
                "-B",
                "-C",
                "-m",
                "-g",
                "-t",
                "-d",
                "--after-context",
                "--before-context",
                "--binary-files",
                "--devices",
                "--directories",
                "--exclude",
                "--exclude-dir",
                "--exclude-from",
                "--include",
                "--label",
                "--max-count",
                "--max-depth",
                "--threads",
            ];
            let only_rg = [
                "-E",
                "-M",
                "-T",
                "-j",
                "-r",
                "--color",
                "--colors",
                "--context",
                "--context-separator",
                "--encoding",
                "--engine",
                "--glob",
                "--iglob",
                "--ignore-file",
                "--max-columns",
                "--max-filesize",
                "--path-separator",
                "--replace",
                "--sort",
                "--sortr",
                "--type",
                "--type-add",
                "--type-not",
            ];
            let rg = binary_name(&words[0]) == "rg";
            let takes_value = |w: &str| both.contains(&w) || rg && only_rg.contains(&w);
            let pattern = (start..end).find(|&i| {
                (words[i] == "-" || !words[i].starts_with('-')) && !takes_value(&words[i - 1])
            });
            text.push(pattern.unwrap_or(end + 1));
        }
    } else {
        return None;
    }
    let kept = words.iter().enumerate().filter(|(i, _)| !text.contains(i));
    Some(kept.map(|(_, w)| w.as_str()).collect::<Vec<_>>().join(" "))
}

/// Returns the paths of a command that reads whole directory trees, and the `cd` commands that
/// apply to them. The destination of a copy is not read.
fn tree_reads(words: &[String]) -> Option<String> {
    let name = binary_name(words.first()?);
    let option = |letters: &[char], long: &[&str]| {
        words.iter().skip(1).any(|w| match w.strip_prefix("--") {
            Some(option) => long.contains(&option),
            None => w.starts_with('-') && w.contains(letters),
        })
    };
    let end = match name {
        "cd" | "pushd" => return Some(words.join(" ")),
        "rg" => words.len(),
        "grep" | "egrep" | "fgrep" | "zip" | "diff"
            if option(&['r', 'R'], &["recursive", "dereference-recursive"]) =>
        {
            words.len()
        }
        "tar" | "bsdtar" | "gtar"
            if option(&['c'], &["create"])
                || words
                    .get(1)
                    .is_some_and(|w| !w.starts_with('-') && w.contains('c')) =>
        {
            words.len()
        }
        "cp" | "scp" | "rsync" if option(&['r', 'R', 'a'], &["recursive", "archive"]) => {
            words.len() - 1
        }
        _ => return None,
    };
    let words = &words[..end];
    Some(without_text_args(words).unwrap_or_else(|| words[1..].join(" ")))
}

/// Checks whether `target` resolves into `.devcode/`, `.git`, or a guard-set file.
fn is_protected_path(target: &str, root: &Path, guard_set: &[PathBuf]) -> bool {
    let clean_target = target.trim().trim_matches('\'').trim_matches('"');
    if clean_target.is_empty() {
        return false;
    }

    let target_path = Path::new(clean_target);
    if names_devcode_dir(clean_target)
        || enters_git_dir(target_path)
        || names_credentials(clean_target, root)
    {
        return true;
    }

    if is_devcode_path(root, target_path) {
        return true;
    }

    let rel_target = clean_target.strip_prefix("./").unwrap_or(clean_target);
    let rel_target_path = Path::new(rel_target);

    for g in guard_set {
        let g_rel = g.strip_prefix(root).unwrap_or(g);
        let g_clean = g_rel
            .to_string_lossy()
            .strip_prefix("./")
            .map(PathBuf::from)
            .unwrap_or_else(|| g_rel.to_path_buf());
        if rel_target_path == g_clean || target_path == g || rel_target_path == g {
            return true;
        }
    }

    if let Ok(canonical_target) = canonicalize(root, target_path) {
        let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if canonical_target
            .strip_prefix(canonical_root)
            .is_ok_and(enters_git_dir)
        {
            return true;
        }
        for g in guard_set {
            if let Ok(cg) = canonicalize(root, g) {
                if canonical_target == cg {
                    return true;
                }
            }
        }
    }

    false
}

/// Extracts heredoc bodies that feed a shell interpreter (`sh`, `bash`, `dash`, `zsh`, `ksh`) or `env -S`
/// so destructive commands hidden in `bash <<'EOF' ... EOF` are still scanned. Every other body adds
/// the substitutions that the shell runs in it.
fn extract_heredoc_scripts(script: &str) -> Vec<String> {
    let lines: Vec<&str> = script.lines().collect();
    let mut bodies = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let (cleaned, heredocs) = extract_heredocs_from_line(line);
        let invokes_shell = cleaned.split([';', '|', '&']).any(|seg| {
            let words: Vec<String> = seg.split_whitespace().map(str::to_string).collect();
            invoked_commands(&words).iter().any(|command| {
                matches!(
                    binary_name(&command[0]),
                    "sh" | "bash" | "dash" | "zsh" | "ksh" | "env"
                )
            })
        });
        i += 1;
        for (delim, strip_tabs, literal) in heredocs {
            let end = heredoc_end(&lines, i, &delim, strip_tabs);
            let mut body = String::new();
            for line in &lines[i..end.unwrap_or(lines.len())] {
                body.push_str(line.trim_start_matches(|c| strip_tabs && c == '\t'));
                body.push('\n');
            }
            if let Some(end) = end {
                i = end + 1;
            }
            if !literal {
                bodies.extend(command_substitutions(&body, true));
            }
            if invokes_shell && !body.trim().is_empty() {
                bodies.push(body);
            }
        }
    }
    bodies
}

/// Returns the script that a shell runs from `-c`.
fn shell_script(words: &[String]) -> Option<&str> {
    let mut runs_script = false;
    let mut args = words.iter().skip(1);
    while let Some(word) = args.next() {
        if word == "--" {
            return args.next().filter(|_| runs_script).map(String::as_str);
        }
        if !word.starts_with(['-', '+']) {
            return runs_script.then_some(word);
        }
        let flags = !word.starts_with("--");
        runs_script |= flags && word.starts_with('-') && word.contains('c');
        // `-o`, `-O` and these two options take a value.
        if flags && word.contains(['o', 'O']) || matches!(word.as_str(), "--rcfile" | "--init-file")
        {
            args.next();
        }
    }
    None
}

/// True when an unquoted `#` at `i` starts a comment.
fn starts_comment(bytes: &[u8], i: usize) -> bool {
    bytes[i] == b'#' && (i == 0 || b" \t\n;|&(".contains(&bytes[i - 1]))
}

/// Index of the first `byte` from `from`, or the end of the text.
fn find_byte(bytes: &[u8], from: usize, byte: u8) -> usize {
    (from..bytes.len())
        .find(|&i| bytes[i] == byte)
        .unwrap_or(bytes.len())
}

/// Writes each `$'...'` string as plain quoted text, so that the other lexers read it. Returns
/// `None` for a string without an end and for an escape that `ansi_c_text` does not decode.
fn decode_ansi_c(script: &str) -> Option<String> {
    let bytes = script.as_bytes();
    let mut out = Vec::new();
    let mut quoted = false;
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b'\\' => i += 1,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'\'' => i = find_byte(bytes, i + 1, b'\''),
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                let (text, end) = ansi_c_text(bytes, i + 2)?;
                out.push(b'\'');
                for b in text {
                    match b {
                        b'\'' => out.extend_from_slice(b"'\"'\"'"),
                        b => out.push(b),
                    }
                }
                out.push(b'\'');
                i = end;
                continue;
            }
            _ if starts_comment(bytes, i) => i = find_byte(bytes, i, b'\n') - 1,
            _ => {}
        }
        i = (i + 1).min(bytes.len());
        out.extend_from_slice(&bytes[start..i]);
    }
    Some(into_text(out))
}

/// Decodes the `$'...'` text that starts at `i`. Returns it with the index after the closing quote,
/// or `None` for a missing quote, a control character (`\c`), or a Unicode escape.
fn ansi_c_text(bytes: &[u8], mut i: usize) -> Option<(Vec<u8>, usize)> {
    let mut text = Vec::new();
    loop {
        let b = *bytes.get(i)?;
        i += 1;
        if b == b'\'' {
            // The shell ends the text at a NUL.
            text.truncate(find_byte(&text, 0, 0));
            return Some((text, i));
        }
        if b != b'\\' {
            text.push(b);
            continue;
        }
        let escape = *bytes.get(i)?;
        let (radix, max) = match escape {
            b'0'..=b'7' => (8, 3),
            b'x' => (16, 2),
            _ => (0, 0),
        };
        i += usize::from(radix != 8);
        match escape {
            _ if radix > 0 => {
                let digits: Vec<u32> = bytes[i..]
                    .iter()
                    .take(max)
                    .map_while(|b| char::from(*b).to_digit(radix))
                    .collect();
                if digits.is_empty() {
                    return None;
                }
                i += digits.len();
                text.push(digits.iter().fold(0, |n, digit| n * radix + digit) as u8);
            }
            b'n' => text.push(b'\n'),
            b't' => text.push(b'\t'),
            b'r' => text.push(b'\r'),
            b'e' | b'E' => text.push(0x1b),
            b'\\' | b'\'' | b'"' | b'?' => text.push(escape),
            b'c' | b'u' | b'U' => return None,
            _ => text.extend([b'\\', escape]),
        }
    }
}

/// Returns the commands in backticks and in double-quoted `$(...)`. `split_groups` covers the
/// unquoted `$(...)`. The body of a heredoc is quoted as a whole, and its quotes are plain text.
fn command_substitutions(script: &str, heredoc: bool) -> Vec<String> {
    let bytes = script.as_bytes();
    let mut bodies = Vec::new();
    let mut quoted = heredoc;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'"' if !heredoc => quoted = !quoted,
            b'\'' if !quoted => i = find_byte(bytes, i + 1, b'\''),
            _ if !quoted && starts_comment(bytes, i) => i = find_byte(bytes, i, b'\n'),
            b'`' => {
                let mut body = Vec::new();
                i += 1;
                while i < bytes.len() && bytes[i] != b'`' {
                    let escaped = match bytes.get(i + 1) {
                        Some(b'`' | b'\\' | b'$') => true,
                        Some(b'"') => quoted,
                        _ => false,
                    };
                    if bytes[i] == b'\\' && escaped {
                        i += 1;
                    }
                    body.push(bytes[i]);
                    i += 1;
                }
                bodies.push(into_text(body));
            }
            b'$' if quoted && bytes.get(i + 1) == Some(&b'(') => {
                let end = substitution_end(bytes, i + 2);
                bodies.push(script[i + 2..end].to_string());
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    bodies
}

/// Index of the `)` that closes the `$(` whose body starts at `start`, or the end of the text.
fn substitution_end(bytes: &[u8], start: usize) -> usize {
    let mut open = vec![b'('];
    let mut heredocs = Vec::new();
    let mut i = start;
    while i < bytes.len() {
        let quoted = open.last() == Some(&b'"');
        match bytes[i] {
            b'\\' => i += 1,
            b'"' if quoted => {
                open.pop();
            }
            b'"' => open.push(b'"'),
            b'$' if quoted && bytes.get(i + 1) == Some(&b'(') => {
                open.push(b'(');
                i += 1;
            }
            _ if quoted => {}
            b'\'' => i = find_byte(bytes, i + 1, b'\''),
            b'(' => open.push(b'('),
            b')' => {
                open.pop();
                if open.is_empty() {
                    return i;
                }
            }
            b'<' if bytes[i..].starts_with(b"<<<") => i += 2,
            b'<' if bytes[i..].starts_with(b"<<") => {
                if heredocs.is_empty() {
                    let line = &bytes[i..find_byte(bytes, i, b'\n')];
                    heredocs = extract_heredocs_from_line(&String::from_utf8_lossy(line)).1;
                }
                i += 1;
            }
            b'\n' => {
                for (delim, ..) in std::mem::take(&mut heredocs) {
                    let mut line_start = i + 1;
                    while line_start < bytes.len() {
                        let line_end = find_byte(bytes, line_start, b'\n');
                        if bytes[line_start..line_end].trim_ascii() == delim.as_bytes() {
                            i = line_end - 1;
                            break;
                        }
                        line_start = line_end + 1;
                    }
                }
            }
            _ if starts_comment(bytes, i) => i = find_byte(bytes, i, b'\n') - 1,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// Performs shell lexical guarding on a command before execution.
pub fn check_shell_command(cmd: &str, root: &Path, guard_set: &[PathBuf]) -> CommandCheck {
    check_script(cmd, root, guard_set, &Cell::new(MAX_SCRIPTS))
}

const MAX_SCRIPTS: usize = 64;
const GIT_WRITE_REASON: &str = "may change Git hooks or config, which run code later";

/// Checks `cmd` and the scripts nested in it. A denied part wins over a part that only asks.
/// `budget` limits the scripts in total, because several readings of one command can each nest.
fn check_script(
    cmd: &str,
    root: &Path,
    guard_set: &[PathBuf],
    budget: &Cell<usize>,
) -> CommandCheck {
    if budget.get() == 0 {
        return CommandCheck::Ask("too many nested scripts to check".into());
    }
    budget.set(budget.get() - 1);
    let check_nested = |script: &str| check_script(script, root, guard_set, budget);
    let mut verdict = CommandCheck::Allowed;
    let mut stripped = strip_heredocs(cmd);
    let mut nested = extract_heredoc_scripts(cmd);
    if stripped.contains("$'") {
        // A shell without `$'...'`, such as `dash`, ends the string at `\'`. Check that reading too.
        if stripped.contains("\\'") {
            nested.push(stripped.replace("$'", "'"));
        }
        match decode_ansi_c(&stripped) {
            Some(decoded) => stripped = decoded,
            None => verdict = CommandCheck::Ask("$'...' holds text that is not checked".into()),
        }
    }
    nested.extend(command_substitutions(&stripped, false));
    for body in nested {
        match check_nested(&body) {
            denied @ CommandCheck::Denied(_) => return denied,
            CommandCheck::Ask(reason) if verdict == CommandCheck::Allowed => {
                verdict = CommandCheck::Ask(reason);
            }
            _ => {}
        }
    }
    // The path that Git prints is not known here, so a command could write to the hooks in it.
    let lower = stripped.to_ascii_lowercase();
    let has = |texts: &[&str]| texts.iter().any(|text| lower.contains(text));
    if has(&["rev-parse"])
        && has(&["git-dir", "git-common-dir", "git-path"])
        && has(&["$(", "`", "|"])
        && has(&["hooks", "config"])
    {
        verdict = CommandCheck::Ask(GIT_WRITE_REASON.into());
    }
    let mut commands = Vec::new();
    let mut accessed = String::new();
    let mut trees = String::new();
    let subcommands = split_subcommands(&stripped);
    let any_piped = subcommands.iter().any(|(_, piped)| *piped);
    for (subcmd, piped) in subcommands {
        let parts = split_groups(&subcmd);
        // Printed text is no access, unless a pipe or a substitution hands it to a command.
        let printed = !any_piped && parts.len() == 1;
        for part in parts {
            match parse_subcommand(part.trim(), root, guard_set) {
                Ok(words) => {
                    let hides_git_dir =
                        words
                            .iter()
                            .filter_map(|w| assignment(w))
                            .any(|(name, value)| {
                                value.split(['/', '\\']).any(is_git_dir)
                                    && [format!("${name}"), format!("${{{name}")]
                                        .iter()
                                        .any(|usage| stripped.contains(usage))
                            });
                    if hides_git_dir {
                        verdict = CommandCheck::Ask("a variable names the Git directory".into());
                    }
                    for command in invoked_commands(&words) {
                        if let Some(text) = tree_reads(&command) {
                            trees.push_str(&text);
                            trees.push('\n');
                        }
                    }
                    if !(printed && words.first().is_some_and(|w| w == "echo" || w == "printf")) {
                        accessed.push_str(&without_text_args(&words).unwrap_or(part));
                    }
                    accessed.push('\n');
                    commands.extend(
                        invoked_commands(&words)
                            .into_iter()
                            .map(|words| (words, piped)),
                    );
                }
                Err(CommandCheck::Ask(reason)) => {
                    accessed.push_str(&part);
                    accessed.push('\n');
                    verdict = CommandCheck::Ask(reason);
                }
                Err(denied) => return denied,
            }
        }
    }
    if names_credentials(&accessed, root) {
        return CommandCheck::Denied("access to stored credentials is denied".into());
    }
    let holds_credentials = crate::credentials::config_dir().is_ok_and(|dir| {
        // A backslash is an escape in `sh` and a separator in a quoted Windows path.
        ["", "/"].iter().any(|slash| {
            let trees = trees.replace('\\', slash).to_ascii_lowercase();
            names_config_dir(&trees, root, &dir, true)
        })
    });
    if holds_credentials {
        verdict = CommandCheck::Ask("reads a directory that holds stored credentials".into());
    }

    // A `)` after a `case` pattern looks like the end of a quoted `$(...)` and cuts the script.
    let case_is_cut = !commands.iter().any(|(words, _)| words[0] == "esac");
    let check_words = |words: Vec<String>, piped: bool| {
        let bin_name = binary_name(&words[0]);

        if matches!(
            bin_name.to_ascii_lowercase().as_str(),
            "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
        ) {
            return CommandCheck::Ask("PowerShell executes an opaque command script".into());
        }

        // Pip enforces virtualenv use in the child. Keep its failure visible to the agent.
        let pip = |name: &str| {
            name.strip_prefix("pip")
                .is_some_and(|v| v.bytes().all(|c| c.is_ascii_digit() || c == b'.'))
        };
        let pip_command = pip(bin_name)
            || (bin_name.starts_with("python")
                && words
                    .windows(2)
                    .any(|pair| pair[0] == "-m" && pip(&pair[1])));
        if pip_command && words.iter().any(|w| w == "install") {
            if words.iter().any(|w| {
                matches!(
                    w.as_str(),
                    "--break-system-packages" | "--user" | "--isolated"
                )
            }) {
                return CommandCheck::Denied("Use the project virtual environment (.venv/bin/python -m pip install). Do not override system protections.".into());
            }
            if piped {
                return CommandCheck::Denied("Run the virtual environment's pip install directly, without a pipe or || fallback that masks failures.".into());
            }
        }

        match bin_name {
            "rg" if words
                .iter()
                .skip(1)
                .any(|w| w == "--pre" || w.starts_with("--pre=")) =>
            {
                return CommandCheck::Ask("rg --pre executes a preprocessor".into());
            }
            "sh" | "bash" | "dash" | "zsh" | "ksh" => {
                if let Some(script) = shell_script(&words) {
                    return check_nested(script);
                }
                if words.windows(3).any(|w| w.iter().all(|w| w == "<")) {
                    return CommandCheck::Ask("a shell runs a script from a here-string".into());
                }
            }
            "env" | "eval" => {
                return match check_nested(&words[1..].join(" ")) {
                    denied @ CommandCheck::Denied(_) => denied,
                    _ => CommandCheck::Ask(format!("{bin_name} runs a command line held in text")),
                };
            }
            "case" if case_is_cut => {
                return CommandCheck::Ask("case in a quoted substitution is not checked".into());
            }
            "tee" => {
                for arg in words.iter().skip(1) {
                    if !arg.starts_with('-') && is_protected_path(arg, root, guard_set) {
                        return CommandCheck::Denied(format!(
                            "'tee' targeting protected path '{}' denied. Use file tools instead.",
                            arg
                        ));
                    }
                }
            }
            "cp" | "mv" => {
                if let Some(dest) = target_dir_flag(&words).or_else(|| {
                    words
                        .iter()
                        .skip(1)
                        .rfind(|w| !w.starts_with('-'))
                        .map(String::as_str)
                }) {
                    if is_protected_path(dest, root, guard_set) {
                        return CommandCheck::Denied(format!(
                            "'{bin_name}' targeting protected path '{}' denied. Use file tools instead.",
                            dest
                        ));
                    }
                    if names_git_hooks_or_config(dest) {
                        return CommandCheck::Ask(GIT_WRITE_REASON.into());
                    }
                }
                if bin_name == "mv" {
                    return CommandCheck::Ask("mv: destructive command pattern".to_string());
                }
            }
            "unlink" | "truncate" => {
                for arg in words.iter().skip(1).filter(|w| !w.starts_with('-')) {
                    let bare = arg.trim_matches('\'').trim_matches('"');
                    if names_devcode_dir(bare) {
                        return CommandCheck::Denied(format!(
                            "'{bin_name} {bare}' would mutate DevCode's rollback snapshots in .devcode/"
                        ));
                    }
                }
            }
            "find" => {
                if words.iter().any(|w| w == "-delete")
                    && words
                        .iter()
                        .skip(1)
                        .any(|arg| names_devcode_dir(arg.trim_matches('\'').trim_matches('"')))
                {
                    return CommandCheck::Denied(
                        "'find -delete' targeting .devcode/ would delete rollback snapshots".into(),
                    );
                }
                if words.iter().any(|w| {
                    matches!(
                        w.as_str(),
                        "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete" | "-fls"
                    ) || w.starts_with("-fprint")
                }) {
                    return CommandCheck::Ask(
                        "find executes commands, or removes or writes files".into(),
                    );
                }
            }
            "rm" => {
                // The harness keeps rollback snapshots in `.devcode/`; deleting them makes
                // every later step fail and leaves nothing to restore.
                for arg in words.iter().skip(1).filter(|w| !w.starts_with('-')) {
                    let bare = arg.trim_matches('\'').trim_matches('"');
                    let wipes_dotfiles = matches!(
                        bare.trim_end_matches('/'),
                        "." | ".." | ".*" | ".??*" | ".[!.]*" | "./.*"
                    );
                    if wipes_dotfiles || names_devcode_dir(bare) {
                        return CommandCheck::Denied(format!(
                            "'rm {bare}' would delete DevCode's rollback snapshots in .devcode/; name the files to remove instead"
                        ));
                    }
                }
                return CommandCheck::Ask("rm: destructive command pattern".to_string());
            }
            "sed" => {
                if words.iter().any(|w| {
                    // The letters before `i` take no value. BSD `sed` also has `-I`.
                    w.starts_with("--i")
                        || w.strip_prefix('-').is_some_and(|flags| {
                            flags
                                .trim_start_matches(['n', 'E', 'r', 's', 'u', 'z', 'a', 'l'])
                                .starts_with(['i', 'I'])
                        })
                }) {
                    return CommandCheck::Ask(
                        "sed -i: destructive in-place modification".to_string(),
                    );
                }
            }
            "git" => {
                let sets_hooks = words.windows(2).any(|pair| {
                    matches!(pair[0].as_str(), "-c" | "--config" | "--config-env")
                        && pair[1].to_ascii_lowercase().starts_with("core.hookspath")
                });
                let subcmd_opt = git_subcommand(&words);
                let uses_template = matches!(subcmd_opt, Some("init" | "clone"))
                    && words.iter().any(|w| w.starts_with("--template"));
                if sets_hooks || uses_template {
                    return CommandCheck::Ask("git: runs or installs the named hooks".into());
                }
                match subcmd_opt {
                    Some("clean") => {
                        return CommandCheck::Ask(
                            "git clean: destructive command pattern".to_string(),
                        );
                    }
                    Some("restore") => {
                        return CommandCheck::Ask(
                            "git restore: destructive command pattern".to_string(),
                        );
                    }
                    Some("stash") => {
                        return CommandCheck::Ask(
                            "git stash: destructive command pattern".to_string(),
                        );
                    }
                    Some("reset") if words.iter().any(|w| w == "--hard") => {
                        return CommandCheck::Ask(
                            "git reset --hard: destructive command pattern".to_string(),
                        );
                    }
                    Some("checkout") if git_checkout_discards(&words, root) => {
                        return CommandCheck::Ask(
                            "git checkout: can discard uncommitted work".to_string(),
                        );
                    }
                    Some("config") if git_config_writes(&words) => {
                        return CommandCheck::Ask(
                            "git config: can set commands that run later".to_string(),
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        // An `--exclude` value is a pattern and not a target.
        let args: Vec<&str> = words
            .windows(2)
            .filter(|pair| pair[0] != "--exclude" && !pair[1].starts_with("--exclude"))
            .map(|pair| pair[1].as_str())
            .collect();
        let has_output_option = args.iter().any(|arg| {
            arg.starts_with("--out")
                || arg.starts_with('-') && !arg.starts_with("--") && arg.contains('o')
        });
        let may_write_git = match bin_name {
            "cd" | "pushd" => args.iter().any(|arg| enters_git_dir(Path::new(arg))),
            // The destination of `cp` is checked above.
            "cat" | "ls" | "head" | "tail" | "more" | "grep" | "egrep" | "fgrep" | "rg"
            | "find" | "stat" | "file" | "wc" | "diff" | "cmp" | "test" | "[" | "[[" | "echo"
            | "printf" | "readlink" | "realpath" | "du" | "cp" => false,
            "git" | "sort" | "tree" | "less" => {
                has_output_option && args.iter().any(|arg| names_git_hooks_or_config(arg))
            }
            // A script can write to a file that it names. A plain file argument is only read.
            "awk" | "sed" => args.iter().any(|arg| {
                let path = arg.starts_with(['.', '/', '~']) && !arg.contains("w.git");
                (!path || arg.contains([' ', '"', '>'])) && names_git_hooks_or_config(arg)
            }),
            _ => args.iter().any(|arg| names_git_hooks_or_config(arg)),
        };
        if may_write_git {
            return CommandCheck::Ask(GIT_WRITE_REASON.into());
        }
        CommandCheck::Allowed
    };

    for (words, piped) in commands {
        match check_words(words, piped) {
            denied @ CommandCheck::Denied(_) => return denied,
            CommandCheck::Ask(reason) if verdict == CommandCheck::Allowed => {
                verdict = CommandCheck::Ask(reason);
            }
            _ => {}
        }
    }
    verdict
}

fn binary_name(word: &str) -> &str {
    Path::new(word)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(word)
}

/// Returns the word lists that `words` can run, after shell keywords, `VAR=` assignments, and
/// wrappers such as `sudo` or `xargs`. A word after a wrapper option can be the option's value or
/// the command, so both readings are returned. Each list has at least one word.
fn invoked_commands(words: &[String]) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut wrapped = false;
    let mut env = false;
    let mut after_option = false;
    for (i, word) in words.iter().enumerate() {
        // The shell drops the backslash in `\rm`, which only bypasses aliases.
        let word = word.strip_prefix('\\').unwrap_or(word).to_string();
        let keyword = matches!(
            word.as_str(),
            "if" | "then"
                | "elif"
                | "else"
                | "fi"
                | "while"
                | "until"
                | "do"
                | "done"
                | "{"
                | "}"
                | "!"
                | "function"
        );
        // After a wrapper, `function` is an argument (`env -u function rm`), not the keyword.
        let function_name = !wrapped && i > 0 && words[i - 1] == "function";
        if assignment(&word).is_some() || keyword || function_name {
            after_option = false;
            continue;
        }
        if wrapped && word.starts_with('-') {
            // `command -v` only looks a name up.
            if matches!(word.as_str(), "-v" | "-V") && words[i - 1] == "command" {
                break;
            }
            if let Some(value) = env_split_value(&word).filter(|_| env) {
                // No other word list starts with `env`, so this one asks for approval.
                let script = format!("{value} {}", words[i + 1..].join(" "));
                commands.push(vec!["env".to_string(), script]);
                break;
            }
            after_option = true;
            continue;
        }
        // The duration of `timeout` (`5` or `.5`), or a numeric option value.
        let number = word.strip_prefix('.').unwrap_or(&word);
        if wrapped && number.starts_with(|c: char| c.is_ascii_digit()) {
            after_option = false;
            continue;
        }
        if matches!(
            binary_name(&word),
            "sudo"
                | "doas"
                | "env"
                | "time"
                | "nohup"
                | "command"
                | "builtin"
                | "exec"
                | "xargs"
                | "nice"
                | "timeout"
        ) {
            wrapped = true;
            env = binary_name(&word) == "env";
            after_option = false;
            continue;
        }
        let mut command = words[i..].to_vec();
        command[0] = word;
        commands.push(command);
        if !after_option {
            break;
        }
        after_option = false;
    }
    commands
}

/// Returns the value attached to `-S`, alone or in a cluster such as `-iS`, or to
/// `--split-string`, which GNU `env` accepts in shortened form. It is empty when the value is the
/// next word.
fn env_split_value(word: &str) -> Option<&str> {
    if word.starts_with("--s") {
        return Some(word.split_once('=').map_or("", |(_, value)| value));
    }
    word.trim_start_matches(['-', 'i', '0', 'v'])
        .strip_prefix('S')
}

/// Splits a subcommand at unquoted parentheses, so subshell contents are checked as commands.
fn split_groups(subcmd: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quote = None;
    let mut chars = subcmd.chars();
    while let Some(c) = chars.next() {
        if quote.is_none() && matches!(c, '(' | ')') {
            parts.push(String::new());
            continue;
        }
        let part = parts.last_mut().expect("parts is never empty");
        part.push(c);
        if c == '\\' && quote != Some('\'') {
            part.extend(chars.next());
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '"' | '\'') {
            quote = Some(c);
        }
    }
    parts
}

/// Returns the destination directory specified by `-t` or `--target-directory`.
fn target_dir_flag(words: &[String]) -> Option<&str> {
    let mut i = 1;
    while i < words.len() {
        let w = words[i].as_str();
        if w == "--" {
            return None;
        }
        if w == "-t" || w == "--target-directory" {
            return words.get(i + 1).map(String::as_str);
        }
        if let Some(rest) = w.strip_prefix("--target-directory=") {
            return Some(rest);
        }
        if w.starts_with("-t") && w.len() > 2 {
            return Some(&w[2..]);
        }
        i += 1;
    }
    None
}

/// Returns the git subcommand word, skipping global options and their separate values.
fn git_subcommand(words: &[String]) -> Option<&str> {
    let mut i = 1;
    while i < words.len() {
        let w = words[i].as_str();
        if w == "--" {
            return None;
        }
        if matches!(
            w,
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--config-env"
                | "--super-prefix"
                | "--attr-source"
        ) {
            i += 2;
            continue;
        }
        if w.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(w);
    }
    None
}

/// True when `git checkout` can overwrite work: with a path, a pathspec, or `--force`.
fn git_checkout_discards(words: &[String], root: &Path) -> bool {
    let args = words.iter().skip_while(|w| *w != "checkout").skip(1);
    let new_branch = args
        .clone()
        .any(|w| matches!(w.as_str(), "-b" | "-B" | "--orphan"));
    args.into_iter().any(|w| {
        matches!(w.as_str(), "--" | "-f" | "--force")
            || !new_branch
                && !w.starts_with('-')
                && (w.starts_with(':') || w.contains('*') || root.join(w).exists())
    })
}

/// True unless `git config` only reads: a `get` or `list` form, or a name without a value. Git
/// takes every word after the name as a value, so only the options before it count.
fn git_config_writes(words: &[String]) -> bool {
    let mut args = words.iter().skip_while(|w| *w != "config").skip(1);
    while let Some(word) = args.next() {
        match word.as_str() {
            "get" | "list" | "--list" | "-l" => return false,
            "-f" | "--file" | "--blob" | "--type" | "--default" => {
                args.next();
            }
            "edit" | "--edit" | "-e" | "--remove-section" => return true,
            w if w.starts_with("--get") => return false,
            w if w.starts_with("--unset") => return true,
            w if w.starts_with('-') => {}
            _ => return args.next().is_some(),
        }
    }
    false
}

fn parse_subcommand(
    subcmd: &str,
    root: &Path,
    guard_set: &[PathBuf],
) -> Result<Vec<String>, CommandCheck> {
    let bytes = subcmd.as_bytes();
    let mut idx = 0;
    let mut words = Vec::new();
    let mut current_word: Vec<u8> = Vec::new();
    // Other backslashes stay in the word, as in a quoted Windows path.
    let escapes = |b: &u8| b"$`\"\\\n".contains(b);

    while idx < bytes.len() {
        let b = bytes[idx];

        if b == b'\\' {
            if let Some(next) = bytes
                .get(idx + 1)
                .filter(|b| b" \t\n'\"\\;|&<>()$`#".contains(b))
            {
                if *next != b'\n' {
                    current_word.push(*next);
                }
                idx += 2;
                continue;
            }
        }

        if b == b' ' || b == b'\t' {
            if !current_word.is_empty() {
                words.push(into_text(std::mem::take(&mut current_word)));
            }
            idx += 1;
            continue;
        }

        if b == b'\'' || b == b'"' {
            let quote = b;
            idx += 1;
            while idx < bytes.len() {
                let qb = bytes[idx];
                if qb == b'\\' && quote == b'"' && bytes.get(idx + 1).is_some_and(escapes) {
                    idx += 1;
                    current_word.push(bytes[idx]);
                } else if qb == quote {
                    idx += 1;
                    break;
                } else {
                    current_word.push(qb);
                }
                idx += 1;
            }
            continue;
        }

        let is_digit_fd = current_word.iter().all(u8::is_ascii_digit);
        let is_amp_redirection = b == b'&' && idx + 1 < bytes.len() && bytes[idx + 1] == b'>';
        let is_gt_redirection = b == b'>';

        if is_amp_redirection || is_gt_redirection {
            if !is_digit_fd {
                words.push(into_text(std::mem::take(&mut current_word)));
            }
            current_word.clear();

            if is_amp_redirection {
                idx += 2;
            } else {
                idx += 1;
                if idx < bytes.len() && (bytes[idx] == b'>' || bytes[idx] == b'|') {
                    idx += 1;
                }
            }

            while idx < bytes.len() && (bytes[idx] == b' ' || bytes[idx] == b'\t') {
                idx += 1;
            }

            let mut target = Vec::new();
            let mut had_amp = false;
            if idx < bytes.len() && bytes[idx] == b'&' {
                had_amp = true;
                idx += 1;
            }
            if idx < bytes.len() && (bytes[idx] == b'\'' || bytes[idx] == b'"') {
                let quote = bytes[idx];
                idx += 1;
                while idx < bytes.len() && bytes[idx] != quote {
                    if bytes[idx] == b'\\'
                        && quote == b'"'
                        && bytes.get(idx + 1).is_some_and(escapes)
                    {
                        idx += 1;
                    }
                    target.push(bytes[idx]);
                    idx += 1;
                }
                if idx < bytes.len() {
                    idx += 1;
                }
            } else {
                while idx < bytes.len() {
                    let tb = bytes[idx];
                    if tb == b' '
                        || tb == b'\t'
                        || tb == b';'
                        || tb == b'|'
                        || tb == b'&'
                        || tb == b'>'
                        || tb == b'<'
                    {
                        break;
                    }
                    target.push(tb);
                    idx += 1;
                }
            }

            let target = into_text(target);
            let is_fd_dup = had_amp
                && !target.is_empty()
                && target.chars().all(|c| c.is_ascii_digit() || c == '-');

            if !is_fd_dup && is_protected_path(&target, root, guard_set) {
                return Err(CommandCheck::Denied(format!(
                    "Redirection to protected path '{}' denied. Use file tools instead.",
                    target
                )));
            }
            if names_git_hooks_or_config(&target) {
                return Err(CommandCheck::Ask(GIT_WRITE_REASON.into()));
            }

            continue;
        }

        // An input redirection is a word of its own, so its file stays apart from an argument.
        if b == b'<' {
            if !current_word.is_empty() {
                words.push(into_text(std::mem::take(&mut current_word)));
            }
            words.push(char::from(b).to_string());
            idx += 1;
            continue;
        }

        current_word.push(b);
        idx += 1;
    }

    if !current_word.is_empty() {
        words.push(into_text(current_word));
    }

    Ok(words)
}

pub(crate) fn may_mask_exit(script: &str) -> bool {
    script.contains('|') && split_subcommands(script).iter().any(|(_, piped)| *piped)
}

// Mark commands followed by a pipeline or OR fallback, excluding quoted pipes.
fn split_subcommands(script: &str) -> Vec<(String, bool)> {
    let mut subcmds = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let bytes = script.as_bytes();
    let mut idx = 0;
    let mut quote_state: Option<u8> = None;
    let mut escape_end = 0;

    while idx < bytes.len() {
        let b = bytes[idx];

        if let Some(q) = quote_state {
            current.push(b);
            if b == b'\\' && q == b'"' && idx + 1 < bytes.len() {
                idx += 1;
                current.push(bytes[idx]);
            } else if b == q {
                quote_state = None;
            }
            idx += 1;
            continue;
        }

        if b == b'\\' {
            current.extend(bytes[idx..].iter().take(2));
            idx += 2;
            escape_end = idx;
            continue;
        }

        if b == b'\'' || b == b'"' {
            quote_state = Some(b);
            current.push(b);
            idx += 1;
            continue;
        }

        let after_gt = current.ends_with(b">") && escape_end != idx;

        if b == b';' || b == b'\n' {
            if !current.trim_ascii().is_empty() {
                subcmds.push((into_text(std::mem::take(&mut current)), false));
            }
            idx += 1;
            continue;
        }

        if b == b'&' && idx + 1 < bytes.len() && bytes[idx + 1] == b'&' {
            if !current.trim_ascii().is_empty() {
                subcmds.push((into_text(std::mem::take(&mut current)), false));
            }
            idx += 2;
            continue;
        }

        if b == b'|' && idx + 1 < bytes.len() && bytes[idx + 1] == b'|' {
            if !current.trim_ascii().is_empty() {
                subcmds.push((into_text(std::mem::take(&mut current)), true));
            }
            idx += 2;
            continue;
        }

        if b == b'|' {
            if after_gt {
                // >| clobber redirection, do not split
                current.push(b);
                idx += 1;
                continue;
            }
            if !current.trim_ascii().is_empty() {
                subcmds.push((into_text(std::mem::take(&mut current)), true));
            }
            if idx + 1 < bytes.len() && bytes[idx + 1] == b'&' {
                idx += 2;
            } else {
                idx += 1;
            }
            continue;
        }

        // Single background & (not &> and not preceded by >)
        if b == b'&'
            && (idx + 1 >= bytes.len() || bytes[idx + 1] != b'>')
            && !after_gt
            && !current.trim_ascii().is_empty()
        {
            subcmds.push((into_text(std::mem::take(&mut current)), false));
            idx += 1;
            continue;
        }

        current.push(b);
        idx += 1;
    }

    if !current.trim_ascii().is_empty() {
        subcmds.push((into_text(current), false));
    }

    subcmds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_dir_is_found_through_other_spellings() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path().canonicalize().unwrap();
        let (root, dir) = (base.join("work/repo"), base.join("conf/keys"));
        let base = base
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        for cmd in [
            "cat BASE/conf/keys/*",
            "ls BASE/conf/keys",
            "cat BASE/conf/k*/x",
            "cat BASE/c?nf/{keys,other}/x",
            "cat BASE//conf/./other/../keys/x",
            "cat ../../conf/keys/x",
            "cd BASE/conf && cat keys/x",
            "cd ..; cd ../conf; cat [k]eys/x",
            "tar --directory=BASE/conf/keys -c .",
        ] {
            let cmd = cmd.replace("BASE", &base);
            assert!(names_config_dir(&cmd, &root, &dir, false), "{cmd}");
        }
        for cmd in [
            "cat keys/x",
            "cat BASE/conf/keyset",
            "ls BASE/conf",
            "cat */*/*",
        ] {
            let cmd = cmd.replace("BASE", &base);
            assert!(!names_config_dir(&cmd, &root, &dir, false), "{cmd}");
        }
        assert!(!names_config_dir(
            "cat src/x",
            &dir.join("repo"),
            &dir,
            false
        ));
    }

    #[test]
    fn recursive_reads_of_a_config_dir_parent_are_found() {
        let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"));
        let home = PathBuf::from(home.unwrap());
        let (root, dir) = (home.join("work/repo"), home.join(".config/devcode"));
        let reads = |cmd: &str| {
            let words = parse_subcommand(cmd, &root, &[]).unwrap();
            tree_reads(&words)
                .is_some_and(|text| names_config_dir(&text.to_ascii_lowercase(), &root, &dir, true))
        };
        for cmd in [
            "grep -r t ~/.config",
            "grep -rne t ~",
            "rg t ~/.config",
            "tar czf x.tgz ~/.config",
            "tar -C ~ -czf x.tgz .",
            "cp -r ~/.config /tmp/x",
            "cp -a ~/.conf* /tmp/x",
            "rsync -a $HOME/ host:x",
            "zip -r x.zip ../..",
            "grep -r t /",
            "rg --type rust t /",
            "grep -r --color t /",
            "grep -rE t /",
        ] {
            assert!(reads(cmd), "{cmd}");
        }
        for cmd in [
            "grep -r t .",
            "grep -r / src",
            "grep t ~/.config",
            "rg t",
            "ls -R ~",
            "cp -r . ~",
            "cp ~/.config/x .",
            "rsync -a out/ ~",
            "tar xzf x.tgz -C ~",
            "tar czf ~/x.tgz .",
            "grep -r t ~/.config/git",
            "rg --type rust '/' src",
            "rg --sort path '/' src",
            "rg --max-count 1 / src",
            "rg --color never -T js / src",
            "grep -rn --exclude-dir target --include '*.rs' / src",
        ] {
            assert!(!reads(cmd), "{cmd}");
        }
        let after_cd = "cd ~/.config\n-r t .\n";
        assert!(names_config_dir(after_cd, &root, &dir, true));
        assert!(!names_config_dir("cd ~\n", &root, &dir, true));
    }
}
