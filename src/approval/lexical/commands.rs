use super::lexer::assignment;
use std::path::Path;

/// Joins the words of a search without its patterns, or of a Git commit without its message. Both
/// are text and not paths. Returns `None` for other commands and when the pattern is unclear.
pub(super) fn without_text_args(words: &[String]) -> Option<String> {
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
pub(super) fn tree_reads(words: &[String]) -> Option<String> {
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

/// Returns the script that a shell runs from `-c`.
pub(super) fn shell_script(words: &[String]) -> Option<&str> {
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

pub(super) fn binary_name(word: &str) -> &str {
    Path::new(word)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(word)
}

/// Returns the word lists that `words` can run, after shell keywords, `VAR=` assignments, and
/// wrappers such as `sudo` or `xargs`. A word after a wrapper option can be the option's value or
/// the command, so both readings are returned. Each list has at least one word.
pub(super) fn invoked_commands(words: &[String]) -> Vec<Vec<String>> {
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

/// Returns the destination directory specified by `-t` or `--target-directory`.
pub(super) fn target_dir_flag(words: &[String]) -> Option<&str> {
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
pub(super) fn git_subcommand(words: &[String]) -> Option<&str> {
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
pub(super) fn git_checkout_discards(words: &[String], root: &Path) -> bool {
    let args = words.iter().skip_while(|w| *w != "checkout").skip(1);
    let new_branch = args
        .clone()
        .any(|w| matches!(w.as_str(), "-b" | "-B" | "--orphan"));
    args.into_iter().any(|w| {
        // The text after `b` or `B` in a cluster is a branch name.
        let flags = w.split(['b', 'B']).next().unwrap_or_default();
        matches!(w.as_str(), "--" | "--force")
            || flags.starts_with('-') && !flags.starts_with("--") && flags.contains('f')
            || !new_branch
                && !w.starts_with('-')
                && (w.starts_with(':') || w.contains('*') || root.join(w).exists())
    })
}

/// True unless `git config` only reads: a `get` or `list` form, or a name without a value. Git
/// takes every word after the name as a value, so only the options before it count.
pub(super) fn git_config_writes(words: &[String]) -> bool {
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
