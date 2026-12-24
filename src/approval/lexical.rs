use crate::guard::path::{canonicalize, is_devcode_path};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum CommandCheck {
    Allowed,
    Ask(String),
    Denied(String),
}

/// Strips multiline heredoc bodies from shell scripts prior to lexical analysis.
pub fn strip_heredocs(script: &str) -> String {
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

        for (delim, strip_tabs) in heredocs {
            while i < lines.len() {
                let cur = lines[i];
                i += 1;
                let test = if strip_tabs {
                    cur.trim_start_matches('\t')
                } else {
                    cur
                };
                if test.trim_end() == delim {
                    break;
                }
            }
        }
    }

    kept_lines.join("\n")
}

fn extract_heredocs_from_line(line: &str) -> (String, Vec<(String, bool)>) {
    let mut cleaned = Vec::new();
    let mut heredocs = Vec::new();
    let bytes = line.as_bytes();
    let mut idx = 0;
    let mut quote_state: Option<u8> = None;

    while idx < bytes.len() {
        let b = bytes[idx];
        if let Some(q) = quote_state {
            cleaned.push(b);
            if b == b'\\' && q == b'"' && idx + 1 < bytes.len() {
                idx += 1;
                cleaned.push(bytes[idx]);
            } else if b == q {
                quote_state = None;
            }
            idx += 1;
            continue;
        }

        if b == b'\'' || b == b'"' {
            quote_state = Some(b);
            cleaned.push(b);
            idx += 1;
            continue;
        }

        if b == b'#' {
            cleaned.extend_from_slice(&bytes[idx..]);
            break;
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
            if idx < bytes.len() && (bytes[idx] == b'\'' || bytes[idx] == b'"') {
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
                    let c = bytes[idx];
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
                    delim.push(c);
                    idx += 1;
                }
            }

            if !delim.is_empty() {
                heredocs.push((into_text(delim), strip_tabs));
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

/// Checks whether `target` resolves into `.devcode/` or a guard-set file.
pub fn is_protected_path(target: &str, root: &Path, guard_set: &[PathBuf]) -> bool {
    let clean_target = target.trim().trim_matches('\'').trim_matches('"');
    if clean_target.is_empty() {
        return false;
    }

    let normalized_slash = clean_target.replace('\\', "/");
    for comp in normalized_slash.split('/') {
        if comp.eq_ignore_ascii_case(".devcode") {
            return true;
        }
    }

    let target_path = Path::new(clean_target);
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

/// Extracts heredoc bodies that feed a shell interpreter (`sh`, `bash`, `dash`, `zsh`, `ksh`)
/// so destructive commands hidden in `bash <<'EOF' ... EOF` are still scanned.
fn extract_shell_heredocs(script: &str) -> Vec<String> {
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
                    "sh" | "bash" | "dash" | "zsh" | "ksh"
                )
            })
        });
        i += 1;
        for (delim, strip_tabs) in heredocs {
            let mut body = String::new();
            while i < lines.len() {
                let cur = lines[i];
                i += 1;
                let test = if strip_tabs {
                    cur.trim_start_matches('\t')
                } else {
                    cur
                };
                if test.trim_end() == delim {
                    break;
                }
                body.push_str(test);
                body.push('\n');
            }
            if invokes_shell && !body.trim().is_empty() {
                bodies.push(body);
            }
        }
    }
    bodies
}

/// Performs shell lexical guarding on a command before execution.
pub fn check_shell_command(cmd: &str, root: &Path, guard_set: &[PathBuf]) -> CommandCheck {
    let stripped = strip_heredocs(cmd);
    let unquoted: String = stripped
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    let lowered = unquoted.to_ascii_lowercase();
    let credential_path = crate::credentials::config_dir()
        .ok()
        .map(|dir| dir.join("credentials.json"));
    let configured_path = credential_path
        .as_ref()
        .is_some_and(|path| unquoted.contains(&*path.to_string_lossy()));
    if lowered.contains("devcode/credentials")
        || lowered.contains("devcode/oauth-")
        || unquoted.contains("DEVCODE_CONFIG_DIR")
        || configured_path
    {
        return CommandCheck::Denied("access to stored credentials is denied".into());
    }
    for body in extract_shell_heredocs(cmd) {
        match check_shell_command(&body, root, guard_set) {
            CommandCheck::Allowed => {}
            other => return other,
        }
    }
    let mut commands = Vec::new();
    for (subcmd, piped) in split_subcommands(&stripped) {
        for part in split_groups(&subcmd) {
            match parse_subcommand(part.trim(), root, guard_set) {
                Ok(parsed) => commands.extend(
                    invoked_commands(&parsed.words)
                        .into_iter()
                        .map(|words| (ParsedSubcommand { words }, piped)),
                ),
                Err(denied) => return CommandCheck::Denied(denied),
            }
        }
    }

    for (parsed, piped) in commands {
        let bin_name = binary_name(&parsed.words[0]);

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
                && parsed
                    .words
                    .windows(2)
                    .any(|pair| pair[0] == "-m" && pip(&pair[1])));
        if pip_command && parsed.words.iter().any(|w| w == "install") {
            if parsed.words.iter().any(|w| {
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
            "rg" if parsed
                .words
                .iter()
                .skip(1)
                .any(|w| w == "--pre" || w.starts_with("--pre=")) =>
            {
                return CommandCheck::Ask("rg --pre executes a preprocessor".into());
            }
            "tee" => {
                for arg in parsed.words.iter().skip(1) {
                    if !arg.starts_with('-') && is_protected_path(arg, root, guard_set) {
                        return CommandCheck::Denied(format!(
                            "'tee' targeting protected path '{}' denied. Use file tools instead.",
                            arg
                        ));
                    }
                }
            }
            "cp" => {
                if let Some(dest) = target_dir_flag(&parsed.words).or_else(|| {
                    parsed
                        .words
                        .iter()
                        .skip(1)
                        .rfind(|w| !w.starts_with('-'))
                        .map(String::as_str)
                }) {
                    if is_protected_path(dest, root, guard_set) {
                        return CommandCheck::Denied(format!(
                            "'cp' targeting protected path '{}' denied. Use file tools instead.",
                            dest
                        ));
                    }
                }
            }
            "mv" => {
                if let Some(dest) = target_dir_flag(&parsed.words).or_else(|| {
                    parsed
                        .words
                        .iter()
                        .skip(1)
                        .rfind(|w| !w.starts_with('-'))
                        .map(String::as_str)
                }) {
                    if is_protected_path(dest, root, guard_set) {
                        return CommandCheck::Denied(format!(
                            "'mv' targeting protected path '{}' denied. Use file tools instead.",
                            dest
                        ));
                    }
                }
                return CommandCheck::Ask("mv: destructive command pattern".to_string());
            }
            "unlink" | "truncate" => {
                for arg in parsed.words.iter().skip(1).filter(|w| !w.starts_with('-')) {
                    let bare = arg.trim_matches('\'').trim_matches('"');
                    let in_devcode = bare
                        .replace('\\', "/")
                        .split('/')
                        .any(|c| c.eq_ignore_ascii_case(".devcode"));
                    if in_devcode {
                        return CommandCheck::Denied(format!(
                            "'{bin_name} {bare}' would mutate DevCode's rollback snapshots in .devcode/"
                        ));
                    }
                }
            }
            "find" => {
                if parsed.words.iter().any(|w| w == "-delete")
                    && parsed.words.iter().skip(1).any(|arg| {
                        let bare = arg.trim_matches('\'').trim_matches('"');
                        bare.replace('\\', "/")
                            .split('/')
                            .any(|c| c.eq_ignore_ascii_case(".devcode"))
                    })
                {
                    return CommandCheck::Denied(
                        "'find -delete' targeting .devcode/ would delete rollback snapshots".into(),
                    );
                }
                if parsed.words.iter().any(|w| {
                    matches!(
                        w.as_str(),
                        "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete"
                    )
                }) {
                    return CommandCheck::Ask("find executes commands or removes files".into());
                }
            }
            "rm" => {
                // The harness keeps rollback snapshots in `.devcode/`; deleting them makes
                // every later step fail and leaves nothing to restore.
                for arg in parsed.words.iter().skip(1).filter(|w| !w.starts_with('-')) {
                    let bare = arg.trim_matches('\'').trim_matches('"');
                    let wipes_dotfiles = matches!(
                        bare.trim_end_matches('/'),
                        "." | ".." | ".*" | ".??*" | ".[!.]*" | "./.*"
                    );
                    let in_devcode = bare
                        .replace('\\', "/")
                        .split('/')
                        .any(|c| c.eq_ignore_ascii_case(".devcode"));
                    if wipes_dotfiles || in_devcode {
                        return CommandCheck::Denied(format!(
                            "'rm {bare}' would delete DevCode's rollback snapshots in .devcode/; name the files to remove instead"
                        ));
                    }
                }
                return CommandCheck::Ask("rm: destructive command pattern".to_string());
            }
            "sed" => {
                if parsed.words.iter().any(|w| {
                    w == "-i"
                        || (w.starts_with("-i") && w.len() > 2)
                        || w == "--in-place"
                        || w.starts_with("--in-place=")
                }) {
                    return CommandCheck::Ask(
                        "sed -i: destructive in-place modification".to_string(),
                    );
                }
            }
            "git" => {
                let subcmd_opt = git_subcommand(&parsed.words);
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
                    Some("reset") if parsed.words.iter().any(|w| w == "--hard") => {
                        return CommandCheck::Ask(
                            "git reset --hard: destructive command pattern".to_string(),
                        );
                    }
                    Some("checkout") if parsed.words.iter().any(|w| w == "--") => {
                        return CommandCheck::Ask(
                            "git checkout --: destructive command pattern".to_string(),
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    CommandCheck::Allowed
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
    let mut after_option = false;
    for (i, word) in words.iter().enumerate() {
        // The shell drops the backslash in `\rm`, which only bypasses aliases.
        let word = word.strip_prefix('\\').unwrap_or(word).to_string();
        let assignment = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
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
        );
        if assignment || keyword {
            after_option = false;
            continue;
        }
        if wrapped && word.starts_with('-') {
            // `command -v` only looks a name up.
            if matches!(word.as_str(), "-v" | "-V") && words[i - 1] == "command" {
                break;
            }
            after_option = true;
            continue;
        }
        // The duration of `timeout`, or a numeric option value.
        if wrapped && word.starts_with(|c: char| c.is_ascii_digit()) {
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

struct ParsedSubcommand {
    words: Vec<String>,
}

fn parse_subcommand(
    subcmd: &str,
    root: &Path,
    guard_set: &[PathBuf],
) -> Result<ParsedSubcommand, String> {
    let bytes = subcmd.as_bytes();
    let mut idx = 0;
    let mut words = Vec::new();
    let mut current_word: Vec<u8> = Vec::new();

    while idx < bytes.len() {
        let b = bytes[idx];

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
                if qb == b'\\' && quote == b'"' && idx + 1 < bytes.len() {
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

        if (is_amp_redirection || is_gt_redirection) && (current_word.is_empty() || is_digit_fd) {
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
                return Err(format!(
                    "Redirection to protected path '{}' denied. Use file tools instead.",
                    target
                ));
            }

            continue;
        }

        current_word.push(b);
        idx += 1;
    }

    if !current_word.is_empty() {
        words.push(into_text(current_word));
    }

    Ok(ParsedSubcommand { words })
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

        if b == b'\'' || b == b'"' {
            quote_state = Some(b);
            current.push(b);
            idx += 1;
            continue;
        }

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
            if current.ends_with(b">") {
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
            && !current.ends_with(b">")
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
