use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DRAFT: AtomicU64 = AtomicU64::new(0);
const MAX_DRAFT_BYTES: usize = 1024 * 1024;

pub(super) fn edit(draft: &str) -> io::Result<String> {
    let spec = std::env::var("VISUAL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| std::env::var("EDITOR").ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "set VISUAL or EDITOR first"))?;
    edit_with(draft, &spec, std::env::vars_os())
}

fn edit_with<I, K, V>(draft: &str, spec: &str, env: I) -> io::Result<String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<std::ffi::OsStr>,
    V: AsRef<std::ffi::OsStr>,
{
    if draft.len() > MAX_DRAFT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "draft exceeds the 1 MiB editor limit",
        ));
    }
    let (program, args) = words(spec)?;
    let mut file = DraftFile::create()?;
    file.file.write_all(draft.as_bytes())?;
    file.file.flush()?;

    let status = Command::new(program)
        .args(args)
        .arg(&file.path)
        .env_clear()
        .envs(crate::guard::env::strip_env(env))
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("editor exited with {status}")));
    }
    let mut output = Vec::new();
    fs::File::open(&file.path)?
        .take((MAX_DRAFT_BYTES + 1) as u64)
        .read_to_end(&mut output)?;
    if output.len() > MAX_DRAFT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "editor output exceeds the 1 MiB limit",
        ));
    }
    String::from_utf8(output).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn words(spec: &str) -> io::Result<(String, Vec<String>)> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    let mut chars = spec.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            word.push(ch);
            escaped = false;
            started = true;
        } else if ch == '\\' && quote.is_none() {
            escaped = true;
            started = true;
        } else if ch == '\\' && quote == Some('"') {
            if matches!(chars.peek(), Some('"' | '\\')) {
                escaped = true;
            } else {
                word.push(ch);
            }
        } else if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            started = true;
        } else if ch.is_whitespace() {
            if started {
                result.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    if escaped || quote.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "malformed editor command quoting",
        ));
    }
    if started {
        result.push(word);
    }
    let Some(program) = result.first().cloned() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "editor command is empty",
        ));
    };
    if program.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "editor executable is empty",
        ));
    }
    Ok((program, result.into_iter().skip(1).collect()))
}

struct DraftFile {
    path: std::path::PathBuf,
    file: fs::File,
}

impl DraftFile {
    fn create() -> io::Result<Self> {
        for _ in 0..16 {
            let id = NEXT_DRAFT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("devcode-draft-{}-{id}", std::process::id()));
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => return Ok(Self { path, file }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a private draft file",
        ))
    }
}

impl Drop for DraftFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_program_and_flags_without_shell_expansion() {
        assert_eq!(
            words("'/tmp/editor with spaces' --title \"a prompt\"").unwrap(),
            (
                "/tmp/editor with spaces".into(),
                vec!["--title".into(), "a prompt".into()]
            )
        );
        assert_eq!(
            words("\"C:\\Program Files\\Editor\" -x").unwrap().0,
            "C:\\Program Files\\Editor"
        );
        assert!(words("editor 'unfinished").is_err());
        assert!(words("editor trailing\\").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn mock_editor_edits_private_draft_and_sensitive_environment_is_removed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let editor = dir.path().join("mock editor");
        let seen = dir.path().join("seen");
        let draft_path = dir.path().join("draft-path");
        fs::write(
            &editor,
            format!(
                "#!/bin/sh\necho \"$1\" > '{}'\n[ \"$(stat -c %a \"$1\" 2>/dev/null || stat -f %Lp \"$1\")\" = 600 ] && echo private > '{}'\n[ -z \"${{GITHUB_TOKEN:-}}\" ] && echo clean >> '{}'\nprintf 'edited' > \"$1\"\n",
                draft_path.display(),
                seen.display(),
                seen.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&editor).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&editor, perms).unwrap();
        let result = edit_with(
            "original",
            &format!("'{}'", editor.display()),
            [("GITHUB_TOKEN", "secret"), ("PATH", "/usr/bin:/bin")],
        )
        .unwrap();
        assert_eq!(result, "edited");
        assert_eq!(fs::read_to_string(seen).unwrap(), "private\nclean\n");
        let draft_path = fs::read_to_string(draft_path).unwrap();
        assert!(!std::path::Path::new(draft_path.trim()).exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_editor_keeps_original_draft_at_the_caller() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let editor = dir.path().join("mock-failure");
        fs::write(&editor, "#!/bin/sh\nprintf 'partial' > \"$1\"\nexit 7\n").unwrap();
        let mut perms = fs::metadata(&editor).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&editor, perms).unwrap();
        let original = "keep this draft".to_owned();
        assert!(edit_with(&original, &editor.display().to_string(), [("PATH", "/bin")]).is_err());
        assert_eq!(original, "keep this draft");
    }

    #[cfg(unix)]
    #[test]
    fn oversized_or_invalid_editor_output_is_rejected_and_cleaned_up() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let editor = dir.path().join("mock-output");
        let paths = dir.path().join("draft-paths");
        fs::write(
            &editor,
            format!(
                "#!/bin/sh\necho \"$2\" >> '{}'\ncase \"$1\" in large) head -c 1048577 /dev/zero | tr '\\000' x > \"$2\" ;; invalid) printf '\\377' > \"$2\" ;; esac\n",
                paths.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&editor).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&editor, perms).unwrap();
        let spec = format!("'{}'", editor.display());
        let env = [("PATH", "/usr/bin:/bin")];
        let original = "keep original".to_owned();
        assert!(edit_with(&original, &format!("{spec} large"), env.iter().copied()).is_err());
        assert!(edit_with(&original, &format!("{spec} invalid"), env.iter().copied()).is_err());
        assert_eq!(original, "keep original");
        for path in fs::read_to_string(paths).unwrap().lines() {
            assert!(!std::path::Path::new(path).exists());
        }
    }
}
