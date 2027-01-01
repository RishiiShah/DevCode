use super::Session;
use crate::{agent, conversation, credentials, state, DevCodeError};

fn git_metadata_dirs(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_dir() {
        std::fs::canonicalize(dot_git).ok()
    } else {
        std::fs::read_to_string(dot_git).ok().and_then(|text| {
            let value = text.trim().strip_prefix("gitdir:")?.trim();
            let path = std::path::PathBuf::from(value);
            std::fs::canonicalize(if path.is_absolute() {
                path
            } else {
                root.join(path)
            })
            .ok()
        })
    };
    let Some(git_dir) = git_dir else {
        return Vec::new();
    };
    let mut dirs = vec![git_dir.clone()];
    if let Ok(value) = std::fs::read_to_string(git_dir.join("commondir")) {
        let path = std::path::PathBuf::from(value.trim());
        let common = if path.is_absolute() {
            path
        } else {
            git_dir.join(path)
        };
        if let Ok(common) = std::fs::canonicalize(common) {
            if !dirs.contains(&common) {
                dirs.push(common);
            }
        }
    }
    dirs
}

impl Session {
    /// Exports the active conversation as Markdown without overwriting any existing file.
    pub fn export(&self, path: &std::path::Path) -> Result<(), DevCodeError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let state_dir = state::dir(&self.root);
        let parent = path.parent().unwrap_or(&self.root);
        let parent =
            std::fs::canonicalize(parent).map_err(|e| DevCodeError::Config(e.to_string()))?;
        let state_dir = std::fs::canonicalize(&state_dir).unwrap_or(state_dir);
        let git_dirs = git_metadata_dirs(&self.root);
        let credentials_dir = credentials::config_dir()
            .ok()
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
        let private_dirs = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .map(|h| {
                [h.join(".ssh"), h.join(".aws")].map(|p| std::fs::canonicalize(&p).unwrap_or(p))
            });
        let target_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if parent.starts_with(&state_dir)
            || git_dirs.iter().any(|p| parent.starts_with(p))
            || credentials_dir
                .as_ref()
                .is_some_and(|p| parent.starts_with(p))
            || private_dirs
                .as_ref()
                .is_some_and(|dirs| dirs.iter().any(|p| parent.starts_with(p)))
            || target_name == ".env"
            || target_name.starts_with(".env.")
            || target_name == ".devcode.json"
        {
            return Err(DevCodeError::Config(
                "refusing to export into a sensitive path".into(),
            ));
        }
        let secrets = credentials::provider_secrets(&self.config).map_err(|e| {
            DevCodeError::Config(format!("cannot read the stored keys to redact: {e}"))
        })?;
        let redact = |text: &str| {
            let text = secrets.iter().fold(text.to_owned(), |text, secret| {
                text.replace(secret, "[REDACTED]")
            });
            self.model().redact_sensitive(&text)
        };
        let mut body = String::new();
        let mut result_index = 0;
        for message in self.full_history() {
            match message.role {
                agent::Role::User => {
                    body.push_str(&format!("## User\n\n{}", redact(&message.content)));
                    if !message.images.is_empty() {
                        body.push_str(&format!("\n\n[attached {} image(s)]", message.images.len()));
                    }
                    body.push_str("\n\n");
                }
                agent::Role::Assistant => {
                    body.push_str(&format!("## Assistant\n\n{}\n", redact(&message.content)));
                    for call in &message.tool_calls {
                        body.push_str(&format!("\n- Tool call: `{}`\n", call.name));
                    }
                    body.push('\n');
                }
                agent::Role::Tool => {
                    body.push_str(&format!("## Tool result\n\n{}\n", redact(&message.content)));
                    if let Some(result) = self.tool_results.get(result_index) {
                        if let Some(diff) = &result.diff {
                            body.push_str(&format!("\n```diff\n{}```\n", redact(diff)));
                        }
                    }
                    body.push('\n');
                    result_index += 1;
                }
                agent::Role::System => {}
            }
        }
        let target = parent.join(
            path.file_name()
                .ok_or_else(|| DevCodeError::Config("invalid export path".into()))?,
        );
        let temp = parent.join(format!(".devcode-export-{}.tmp", conversation::new_id()));
        let result = (|| {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::hard_link(&temp, &target)?;
            std::fs::remove_file(&temp)?;
            conversation::sync_directory(&parent)?;
            Ok::<_, std::io::Error>(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map_err(|e| DevCodeError::Config(format!("export failed: {e}")))
    }
}
