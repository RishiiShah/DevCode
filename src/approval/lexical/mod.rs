mod commands;
mod lexer;
mod paths;

use crate::guard::path::enters_git_dir;
use commands::{
    binary_name, git_checkout_discards, git_config_writes, git_subcommand, invoked_commands,
    shell_script, target_dir_flag, tree_reads, without_text_args,
};
pub(crate) use lexer::may_mask_exit;
use lexer::{
    assignment, command_substitutions, decode_ansi_c, parse_subcommand, split_groups,
    split_heredocs, split_subcommands,
};
use paths::{
    is_git_dir, is_protected_path, names_config_dir, names_credentials, names_devcode_dir,
    names_git_hooks_or_config,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum CommandCheck {
    Allowed,
    Ask(String),
    Denied(String),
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
    // `sh` reads `\` before a CRLF as an escaped CR, so the next line is a command of its own.
    let cmd = &cmd.replace("\\\r\n", "\\ \n");
    let check_nested = |script: &str| check_script(script, root, guard_set, budget);
    let mut verdict = CommandCheck::Allowed;
    let mut unclear = false;
    let Some((mut stripped, mut nested)) = split_heredocs(cmd, &mut unclear) else {
        return CommandCheck::Ask("too many heredocs without an end to check".into());
    };
    // After the `)` of a subshell `#` starts a comment, but not after the one of `$(...)`. Check both.
    if cmd.contains(")#") {
        nested.push(cmd.replace(")#", ") #"));
    }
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
    nested.extend(command_substitutions(&stripped, false, &mut unclear));
    if unclear {
        verdict = CommandCheck::Ask("shells can read a `<<` in this command in two ways".into());
    }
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
                    Some("switch")
                        if words.iter().any(|w| {
                            // The text after `c` or `C` in a cluster is a branch name.
                            let flags = w.split(['c', 'C']).next().unwrap_or_default();
                            matches!(w.as_str(), "--force" | "--discard-changes")
                                || flags.starts_with('-')
                                    && !flags.starts_with("--")
                                    && flags.contains('f')
                        }) =>
                    {
                        return CommandCheck::Ask(
                            "git switch: can discard uncommitted work".to_string(),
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
