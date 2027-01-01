use crate::guard::path::{canonicalize, enters_git_dir, is_devcode_path};
use std::path::{Path, PathBuf};

pub(super) fn names_devcode_dir(path: &str) -> bool {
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
pub(super) fn names_config_dir(script: &str, root: &Path, dir: &Path, parents: bool) -> bool {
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
pub(super) fn is_git_dir(part: &str) -> bool {
    part.eq_ignore_ascii_case(".git")
        || part.starts_with('.')
            && part.contains(['*', '?', '['])
            && globset::Glob::new(part).is_ok_and(|g| g.compile_matcher().is_match(".git"))
}

/// True when `word` holds a path to the hooks or the config of a Git directory.
pub(super) fn names_git_hooks_or_config(word: &str) -> bool {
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
pub(super) fn names_credentials(script: &str, root: &Path) -> bool {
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

/// Checks whether `target` resolves into `.devcode/`, `.git`, or a guard-set file.
pub(super) fn is_protected_path(target: &str, root: &Path, guard_set: &[PathBuf]) -> bool {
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

#[cfg(test)]
mod tests {
    use super::super::commands::tree_reads;
    use super::super::lexer::parse_subcommand;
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
