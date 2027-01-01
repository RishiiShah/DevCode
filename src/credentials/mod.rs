mod provider_auth;
mod store;

pub(crate) use provider_auth::{provider_secrets, redactable};
pub use provider_auth::{ProviderAuth, ResolvedAuth};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
pub use store::{
    connector_of, ensure_api_key_slot_allowed, has_key, is_oauth_slot, load, parse_slot,
    remove_key, save, selected_key, selected_slot_name, set_key, stored_key, switched_key,
};
pub(crate) use store::{delete_aux_secret, has_aux_secret, load_aux_secret, save_aux_secret};

pub fn config_dir() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("DEVCODE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir).join("devcode"));
    }
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir).join("devcode"));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    Ok(PathBuf::from(home).join(".config/devcode"))
}

/// Account rows for `/connections` and `auth list` (OpenCode-style source column).
/// Never includes key material. The selected credential is marked with ` *`.
/// Named slots (`nim:work`) are `stored`, not custom.
pub fn account_lines_with_oauth_slots(
    entries: &BTreeMap<String, String>,
    active: Option<&str>,
    oauth_slots: &[String],
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for preset in &crate::config::PRESETS {
        seen.insert(preset.name.to_string());
        let stored = entries.contains_key(preset.name);
        let env_ok = !preset.api_key_env.is_empty()
            && std::env::var(preset.api_key_env)
                .ok()
                .is_some_and(|v| !v.is_empty());
        let source = match (stored, env_ok) {
            (true, true) => "stored+env",
            (true, false) => "stored",
            (false, true) => "env",
            (false, false) => "missing",
        };
        let mark = if active == Some(preset.name) {
            " *"
        } else {
            ""
        };
        lines.push(format!("{}  {}{}", preset.name, source, mark));
    }
    for slot in oauth_slots {
        let mark = if active == Some(slot.as_str()) {
            " *"
        } else {
            ""
        };
        lines.push(format!("{slot}  stored (oauth){mark}"));
    }
    for name in entries.keys() {
        if seen.contains(name.as_str()) || is_oauth_slot(name) {
            continue;
        }
        let mark = if active == Some(name.as_str()) {
            " *"
        } else {
            ""
        };
        if parse_slot(name).is_some() {
            lines.push(format!("{name}  stored{mark}"));
        } else {
            lines.push(format!("{name}  stored (custom){mark}"));
        }
    }
    lines
}

pub fn ensure_outside_workspace(root: &Path, dir: &Path) -> io::Result<()> {
    let absolute = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        root.join(dir)
    };
    let mut parent = absolute.as_path();
    while !parent.exists() {
        parent = parent.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid credentials directory")
        })?;
    }
    if parent.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "credentials directory must be outside the workspace",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_lines_mark_only_the_selected_slot() {
        let mut entries = BTreeMap::new();
        entries.insert("nim".into(), "plain-secret".into());
        entries.insert("nim:work".into(), "slot-secret".into());
        entries.insert("custom-lab".into(), "custom-secret".into());
        let selected = account_lines_with_oauth_slots(&entries, Some("nim:work"), &[]);
        assert!(
            selected
                .iter()
                .any(|l| l.starts_with("nim:work  stored") && l.contains('*')),
            "{selected:?}"
        );
        assert!(
            selected
                .iter()
                .any(|l| l.starts_with("nim  ") && !l.contains('*')),
            "{selected:?}"
        );
        assert!(
            selected
                .iter()
                .any(|l| l.starts_with("custom-lab  stored (custom)") && !l.contains('*')),
            "{selected:?}"
        );
        assert!(
            !selected
                .iter()
                .any(|l| l.contains("nim:work") && l.contains("custom")),
            "{selected:?}"
        );
        let plain = account_lines_with_oauth_slots(&entries, Some("nim"), &[]);
        assert!(
            plain
                .iter()
                .any(|l| l.starts_with("nim  ") && l.contains('*')),
            "{plain:?}"
        );
        assert!(
            plain
                .iter()
                .any(|l| l.starts_with("nim:work  stored") && !l.contains('*')),
            "{plain:?}"
        );
        let text = selected.join("\n");
        assert!(!text.contains("plain-secret"));
        assert!(!text.contains("slot-secret"));
        assert!(!text.contains("custom-secret"));
    }
}
