use super::commands::{binary_name, invoked_commands};
use super::paths::{is_protected_path, names_git_hooks_or_config};
use super::{CommandCheck, GIT_WRITE_REASON};
use std::path::{Path, PathBuf};

/// A script with more unterminated heredocs asks, because each of them costs a search to its end.
const MAX_UNTERMINATED: usize = 16;

struct Heredoc {
    delim: Vec<u8>,
    strip_tabs: bool,
    /// The shell expands nothing in the body.
    literal: bool,
    /// Directly in `$(...)`, where `EOF)` also ends the body.
    in_substitution: bool,
}

impl Heredoc {
    fn trim_tabs<'a>(&self, mut line: &'a [u8]) -> &'a [u8] {
        while let (true, [b'\t', rest @ ..]) = (self.strip_tabs, line) {
            line = rest;
        }
        line
    }

    /// Finds the end of the body that starts at `from`, and the index where the script goes on.
    /// Without an end, the `<<` may be no heredoc at all, so the caller keeps the lines as commands.
    /// Sets `unclear` when shells end the body at different lines: `bash` at `EOF)`, `dash` after it.
    fn end(&self, bytes: &[u8], from: usize, unclear: &mut bool) -> Option<(usize, usize)> {
        let mut start = from;
        let mut paren_end = None;
        while start < bytes.len() {
            let line_end = find_byte(bytes, start, b'\n');
            let line = self.trim_tabs(&bytes[start..line_end]);
            if line == self.delim {
                *unclear |= paren_end.is_some();
                return paren_end.or(Some((start, (line_end + 1).min(bytes.len()))));
            }
            let rest = line.strip_prefix(&self.delim[..]);
            if let Some(rest) = rest.filter(|r| self.in_substitution && r.starts_with(b")")) {
                paren_end = paren_end.or(Some((start, line_end - rest.len())));
            }
            start = line_end + 1;
        }
        paren_end
    }
}

/// For each `(`, the index of the `)` that closes it. Every other index holds 0.
fn closing_parens(bytes: &[u8]) -> Vec<usize> {
    let mut closers = vec![0; bytes.len()];
    let mut open = Vec::new();
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' => open.push(i),
            b')' => {
                if let Some(start) = open.pop() {
                    closers[start] = i;
                }
            }
            _ => {}
        }
    }
    closers
}

/// Returns the script without its heredocs, and the scripts that the heredocs hold: a body that
/// feeds a shell interpreter (`sh`, `bash`, `dash`, `zsh`, `ksh`) or `env -S`, so destructive
/// commands hidden in `bash <<'EOF' ... EOF` are still scanned, and the substitutions that the shell
/// runs in every other body and in double quotes. Returns `None` above `MAX_UNTERMINATED`. Sets
/// `unclear` when shells can read a `<<` in two ways.
pub(super) fn split_heredocs(script: &str, unclear: &mut bool) -> Option<(String, Vec<String>)> {
    let script = script.replace("\r\n", "\n");
    let bytes = script.as_bytes();
    let closers = closing_parens(bytes);
    let mut kept_lines = Vec::new();
    let mut bodies = Vec::new();
    let mut unterminated = 0;
    let mut open = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let (cleaned, heredocs, next) =
            extract_heredocs(bytes, i, &closers, &mut open, &mut bodies, unclear);
        i = next;
        let invokes_shell = !heredocs.is_empty()
            && cleaned.split([';', '|', '&']).any(|seg| {
                let words: Vec<String> = seg.split_whitespace().map(str::to_string).collect();
                invoked_commands(&words).iter().any(|command| {
                    matches!(
                        binary_name(&command[0]),
                        "sh" | "bash" | "dash" | "zsh" | "ksh" | "env"
                    )
                })
            });
        for heredoc in heredocs {
            let end = heredoc.end(bytes, i, unclear);
            let body: Vec<u8> = bytes[i..end.map_or(bytes.len(), |(end, _)| end)]
                .split_inclusive(|b| *b == b'\n')
                .flat_map(|line| heredoc.trim_tabs(line))
                .copied()
                .collect();
            let body = into_text(body);
            if let Some((_, next)) = end {
                i = next;
            } else {
                unterminated += 1;
                if unterminated > MAX_UNTERMINATED {
                    return None;
                }
            }
            if !heredoc.literal {
                bodies.extend(command_substitutions(&body, true, unclear));
            }
            if invokes_shell && !body.trim().is_empty() {
                bodies.push(body);
            }
        }
        kept_lines.push(cleaned);
    }
    Some((kept_lines.join("\n"), bodies))
}

/// Returns the line that starts at `idx` without its heredocs, the heredocs, and the index of the
/// next line. A quoted line break does not end the line. `closers` holds the result of
/// `closing_parens`. `open` holds the open parentheses: `(`, or for `$(` a `$`. The scripts of the
/// double-quoted `$(...)` go to `substitutions`.
fn extract_heredocs(
    bytes: &[u8],
    mut idx: usize,
    closers: &[usize],
    open: &mut Vec<u8>,
    substitutions: &mut Vec<String>,
    unclear: &mut bool,
) -> (String, Vec<Heredoc>, usize) {
    let mut cleaned = Vec::new();
    let mut heredocs = Vec::new();
    let mut quote_state: Option<u8> = None;
    let mut ansi_c = false;
    let mut escape_end = usize::MAX;
    let mut expansions = 0usize;

    while idx < bytes.len() {
        let b = bytes[idx];
        let escapes = b == b'\\' && idx + 1 < bytes.len();
        if let Some(q) = quote_state {
            if q == b'"' && bytes[idx..].starts_with(b"$(") {
                // Its quotes are apart from the outer ones, so the outer text keeps none of them.
                let end = substitution_end(bytes, idx + 2, unclear);
                let body = &bytes[idx + 2..end];
                substitutions.push(into_text(body.to_vec()));
                cleaned.extend_from_slice(b"$(");
                cleaned.extend(body.iter().filter(|b| !b"\"\\`".contains(b)));
                idx = end;
                continue;
            }
            if q == b'"' && b == b'`' {
                let (body, end) = backtick_body(bytes, idx, true);
                if end < bytes.len() {
                    cleaned.extend_from_slice(b"$(");
                    cleaned.extend(body.iter().filter(|b| !b"\"\\`".contains(b)));
                    cleaned.push(b')');
                    substitutions.push(into_text(body));
                    idx = end + 1;
                    continue;
                }
            }
            cleaned.push(b);
            // `$$` is the process ID, so a `(` after it is text.
            let pid = q == b'"' && bytes[idx..].starts_with(b"$$");
            if pid || escapes && (q == b'"' || ansi_c) {
                idx += 1;
                cleaned.push(bytes[idx]);
            } else if b == q {
                quote_state = None;
            }
            idx += 1;
            continue;
        }

        if b == b'\n' {
            idx += 1;
            break;
        }

        if escapes {
            // The shell joins the next line, so the body of a heredoc starts after that one.
            if bytes[idx + 1] != b'\n' {
                cleaned.extend_from_slice(&bytes[idx..idx + 2]);
                escape_end = cleaned.len();
            }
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

        // `cleaned` has the joined lines, so the character before the `#` is the one the shell sees.
        let hash = cleaned.len();
        if b == b'#'
            && expansions == 0
            && escape_end != hash
            && (hash == 0 || starts_comment(&[cleaned[hash - 1], b], 1))
        {
            let end = find_byte(bytes, idx, b'\n');
            cleaned.extend_from_slice(&bytes[idx..end]);
            idx = end;
            continue;
        }

        // Arithmetic ends at `))`, and `<<` is a shift in it. But a quoted `))` can
        // be text in a subshell, where `<<` starts a heredoc. In `dash`, `((` without `$` always
        // opens subshells, so there a comment or a heredoc body can hold the `))` too.
        if bytes[idx..].starts_with(b"((") {
            let inner = closers.get(idx + 1).copied().unwrap_or(0);
            if inner > 0 && bytes.get(inner + 1) == Some(&b')') {
                let span = &bytes[idx..inner + 2];
                let text: &[u8] = if cleaned.ends_with(b"$") {
                    b"'\"\\"
                } else {
                    b"'\"\\#\n"
                };
                if !span.iter().any(|b| text.contains(b)) {
                    cleaned.extend_from_slice(span);
                    idx = inner + 2;
                    continue;
                }
                *unclear |= span.windows(2).any(|pair| pair == b"<<");
            }
        }

        if b == b'<' && idx + 1 < bytes.len() && bytes[idx + 1] == b'<' {
            if idx + 2 < bytes.len() && bytes[idx + 2] == b'<' {
                // <<< herestring in bash, keep as is
                cleaned.extend_from_slice(b"<<<");
                idx += 3;
                continue;
            }

            let (heredoc, next) = read_heredoc(bytes, idx, open.last() == Some(&b'$'));
            idx = next;
            if let Some(heredoc) = heredoc {
                heredocs.push(heredoc);
                cleaned.push(b' ');
            }
            continue;
        }

        match b {
            b'(' => open.push(if cleaned.ends_with(b"$") { b'$' } else { b'(' }),
            b')' => {
                open.pop();
            }
            b'{' if cleaned.ends_with(b"$") && escape_end != cleaned.len() => expansions += 1,
            b'}' => expansions = expansions.saturating_sub(1),
            _ => {}
        }
        cleaned.push(b);
        idx += 1;
    }

    (into_text(cleaned), heredocs, idx)
}

/// Reads the `<<` or `<<-` at `idx` and its delimiter. Returns the index after them, and no heredoc
/// for an empty delimiter.
fn read_heredoc(bytes: &[u8], mut idx: usize, in_substitution: bool) -> (Option<Heredoc>, usize) {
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
        while idx < bytes.len() && bytes[idx] != b'\n' && bytes[idx] != delim_quote {
            delim.push(bytes[idx]);
            idx += 1;
        }
        if idx < bytes.len() {
            idx += 1;
        }
    } else {
        while idx < bytes.len() {
            let mut c = bytes[idx];
            if b" \t\n;|&><)(".contains(&c) {
                break;
            }
            if bytes[idx..].starts_with(b"\\\n") {
                idx += 2;
                continue;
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

    let heredoc = (!delim.is_empty()).then_some(Heredoc {
        delim,
        strip_tabs,
        literal,
        in_substitution,
    });
    (heredoc, idx)
}

/// The lexers split only at ASCII bytes, so each piece of a valid command is valid UTF-8.
fn into_text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Splits a `NAME=value` word.
pub(super) fn assignment(word: &str) -> Option<(&str, &str)> {
    word.split_once('=').filter(|(name, _)| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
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
pub(super) fn decode_ansi_c(script: &str) -> Option<String> {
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

/// Returns the commands in backticks, and in the `$(...)` of a heredoc. `split_heredocs` covers the
/// double-quoted `$(...)`, and `split_groups` the unquoted ones. The body of a heredoc is quoted as
/// a whole, and its quotes are plain text.
/// For `unclear` see `Heredoc::end`.
pub(super) fn command_substitutions(
    script: &str,
    heredoc: bool,
    unclear: &mut bool,
) -> Vec<String> {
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
                let (body, end) = backtick_body(bytes, i, quoted);
                bodies.push(into_text(body));
                i = end;
            }
            b'$' if heredoc && bytes.get(i + 1) == Some(&b'(') => {
                let end = substitution_end(bytes, i + 2, unclear);
                bodies.push(script[i + 2..end].to_string());
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    bodies
}

/// The script of the backtick pair that opens at `start`, and the index of the closing backtick, or
/// the end of the text. `quoted` is true in double quotes.
fn backtick_body(bytes: &[u8], start: usize, quoted: bool) -> (Vec<u8>, usize) {
    let mut body = Vec::new();
    let mut i = start + 1;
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
    (body, i.min(bytes.len()))
}

/// Index of the `)` that closes the `$(` whose body starts at `start`, or the end of the text.
fn substitution_end(bytes: &[u8], start: usize, unclear: &mut bool) -> usize {
    let mut open = vec![b'('];
    let mut heredocs = Vec::new();
    let mut unterminated = 0;
    let mut i = start;
    while i < bytes.len() {
        let quoted = open.last() == Some(&b'"');
        match bytes[i] {
            b'\\' => i += 1,
            b'`' => i = backtick_body(bytes, i, quoted).1,
            b'"' if quoted => {
                open.pop();
            }
            b'"' => open.push(b'"'),
            b'$' if quoted && bytes.get(i + 1) == Some(&b'$') => i += 1,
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
                let (heredoc, next) = read_heredoc(bytes, i, true);
                heredocs.extend(heredoc);
                i = next - 1;
            }
            b'\n' => {
                for heredoc in std::mem::take(&mut heredocs) {
                    if let Some((_, next)) = heredoc.end(bytes, i + 1, unclear) {
                        i = next - 1;
                    } else {
                        unterminated += 1;
                        if unterminated > MAX_UNTERMINATED {
                            // The check of the whole rest asks for the same reason.
                            return bytes.len();
                        }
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

/// Splits a subcommand at unquoted parentheses, so subshell contents are checked as commands.
pub(super) fn split_groups(subcmd: &str) -> Vec<String> {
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

pub(super) fn parse_subcommand(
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
pub(super) fn split_subcommands(script: &str) -> Vec<(String, bool)> {
    let mut subcmds = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let bytes = script.as_bytes();
    let mut idx = 0;
    let mut quote_state: Option<u8> = None;
    let mut escape_end = usize::MAX;
    // `#` is no comment in `${...}`.
    let mut expansions = 0usize;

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

        if expansions == 0 && escape_end != idx && starts_comment(bytes, idx) {
            let end = find_byte(bytes, idx, b'\n');
            current.extend_from_slice(&bytes[idx..end]);
            idx = end;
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

        match b {
            b'{' if current.ends_with(b"$") && escape_end != idx => expansions += 1,
            b'}' => expansions = expansions.saturating_sub(1),
            _ => {}
        }
        current.push(b);
        idx += 1;
    }

    if !current.trim_ascii().is_empty() {
        subcmds.push((into_text(current), false));
    }

    subcmds
}
