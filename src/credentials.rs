use crate::platform::{create_private, is_private, open_nofollow, set_mode};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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

#[derive(Debug)]
enum StoreMode {
    File,
    Auto,
}

fn store_mode() -> io::Result<StoreMode> {
    match std::env::var("DEVCODE_CREDENTIALS_STORE") {
        Err(std::env::VarError::NotPresent) => parse_store_mode(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "DEVCODE_CREDENTIALS_STORE is not valid Unicode",
        )),
        Ok(value) => parse_store_mode(Some(&value)),
    }
}

fn parse_store_mode(value: Option<&str>) -> io::Result<StoreMode> {
    match value.unwrap_or("file") {
        "file" => Ok(StoreMode::File),
        "auto" => Ok(StoreMode::Auto),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "DEVCODE_CREDENTIALS_STORE must be \"file\" or \"auto\"",
        )),
    }
}

enum Get {
    Found(String),
    Missing,
    Unavailable(io::Error),
}

impl std::fmt::Debug for Get {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Get::Found(_) => f.write_str("Found(..)"),
            Get::Missing => f.write_str("Missing"),
            Get::Unavailable(err) => write!(f, "Unavailable({err})"),
        }
    }
}

#[derive(Debug)]
struct KeyringUnavailable {
    message: String,
}

impl std::fmt::Display for KeyringUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for KeyringUnavailable {}

fn keyring_unavailable(message: impl Into<String>) -> io::Error {
    io::Error::other(KeyringUnavailable {
        message: message.into(),
    })
}

fn is_keyring_unavailable(err: &io::Error) -> bool {
    err.get_ref()
        .is_some_and(|inner| inner.is::<KeyringUnavailable>())
}

pub fn load(dir: &Path) -> io::Result<BTreeMap<String, String>> {
    load_accounts_from(dir, store_mode()?, &OsKeyring)
}

pub fn save(dir: &Path, entries: &BTreeMap<String, String>) -> io::Result<()> {
    save_accounts_from(dir, entries, store_mode()?, &OsKeyring)
}

/// Loads an auxiliary secret blob (e.g. OAuth tokens) respecting `DEVCODE_CREDENTIALS_STORE`.
pub(crate) fn load_aux_secret(
    dir: &Path,
    keyring_account: &str,
    filename: &str,
) -> io::Result<Option<String>> {
    load_aux_secret_from(dir, keyring_account, filename, store_mode()?, &OsKeyring)
}

fn load_aux_secret_from(
    dir: &Path,
    keyring_account: &str,
    filename: &str,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<Option<String>> {
    let from_file = open_private(&dir.join(filename))
        .and_then(|file| file.map(std::io::read_to_string).transpose());
    // A keyring save removes the file, so a file with a token is newer than the keyring entry.
    let has_token = matches!(&from_file, Ok(Some(raw))
        if serde_json::from_str::<serde_json::Value>(raw)
            .is_ok_and(|v| v["access_token"].as_str().is_some_and(|token| !token.is_empty())));
    if matches!(mode, StoreMode::Auto) && !has_token {
        if let Get::Found(raw) = keyring.get_account(keyring_account)? {
            return Ok(Some(raw));
        }
    }
    from_file
}

/// Saves an auxiliary secret blob atomically with 0600 permissions (or OS keyring in `auto` mode).
pub(crate) fn save_aux_secret(
    dir: &Path,
    keyring_account: &str,
    filename: &str,
    payload: &str,
) -> io::Result<()> {
    if matches!(store_mode()?, StoreMode::Auto) {
        match OsKeyring.set_account(keyring_account, payload) {
            Ok(()) => return remove_if_present(&dir.join(filename)),
            Err(err) if is_keyring_unavailable(&err) => {}
            Err(err) => return Err(err),
        }
    }
    let newline = if payload.ends_with('\n') { "" } else { "\n" };
    write_private(dir, filename, &format!("{payload}{newline}"))
}

/// Removes an auxiliary secret from the OS keyring (in `auto` mode) and from the fallback file.
/// An unreachable keyring is skipped: `load_aux_secret` could not read from it either.
pub(crate) fn delete_aux_secret(
    dir: &Path,
    keyring_account: &str,
    filename: &str,
) -> io::Result<()> {
    if matches!(store_mode()?, StoreMode::Auto) {
        OsKeyring.delete_account(keyring_account)?;
    }
    remove_if_present(&dir.join(filename))
}

pub(crate) fn has_aux_secret(dir: &Path, keyring_account: &str, filename: &str) -> bool {
    load_aux_secret(dir, keyring_account, filename)
        .ok()
        .flatten()
        .is_some_and(|s| !s.trim().is_empty())
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Opens a secrets file, or returns `None` when it does not exist. Rejects one that others can read.
fn open_private(path: &Path) -> io::Result<Option<fs::File>> {
    let mut opts = OpenOptions::new();
    open_nofollow(opts.read(true));
    let file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !is_private(&file.metadata()?) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "credentials file permissions are too open; run chmod 600 {}",
                path.display()
            ),
        ));
    }
    Ok(Some(file))
}

/// Replaces `filename` atomically with a file that only the user can read.
fn write_private(dir: &Path, filename: &str, content: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = dir.join(format!(".{filename}-{}-{nonce}.tmp", std::process::id()));
    let result = (|| {
        let mut file =
            create_private(OpenOptions::new().write(true).create_new(true)).open(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, dir.join(filename))?;
        crate::conversation::sync_directory(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn load_file(dir: &Path) -> io::Result<BTreeMap<String, String>> {
    match open_private(&dir.join(CREDENTIALS_FILE))? {
        Some(file) => serde_json::from_reader(file)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid credentials file")),
        None => Ok(BTreeMap::new()),
    }
}

/// Entries saved while the keyring was unavailable. A corrupt file must not hide the keys that the
/// keyring holds, so it only causes a warning.
fn load_file_beside_keyring(dir: &Path) -> io::Result<BTreeMap<String, String>> {
    match load_file(dir) {
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                eprintln!(
                    "warning: ignoring {}: {e}; using the keyring",
                    dir.join(CREDENTIALS_FILE).display()
                );
            });
            Ok(BTreeMap::new())
        }
        loaded => loaded,
    }
}

fn save_file(dir: &Path, entries: &BTreeMap<String, String>) -> io::Result<()> {
    let json = serde_json::to_string(entries).map_err(io::Error::other)?;
    write_private(dir, CREDENTIALS_FILE, &format!("{json}\n"))
}

fn parse_entries(raw: &str) -> io::Result<BTreeMap<String, String>> {
    serde_json::from_str(raw)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid credentials file"))
}

const CREDENTIALS_FILE: &str = "credentials.json";
const KEYRING_SERVICE: &str = "devcode";
const KEYRING_ACCOUNT: &str = "credentials";
const KEYRING_INDEX_ACCOUNT: &str = "credentials-index";
const KEYRING_PROBE_ACCOUNT: &str = "credentials-probe";
const KEYRING_SLOT_PREFIX: &str = "slot:";

fn keyring_entry(account: &str) -> keyring::Result<keyring::Entry> {
    #[cfg(target_os = "linux")]
    {
        let store: std::sync::Arc<keyring::CredentialStore> =
            dbus_secret_service_keyring_store::Store::new()?;
        keyring::Entry::new_in_store(&store, KEYRING_SERVICE, account)
    }
    #[cfg(not(target_os = "linux"))]
    keyring::Entry::new(KEYRING_SERVICE, account)
}

struct OsKeyring;

trait AccountKeyring {
    fn get_account(&self, account: &str) -> io::Result<Get>;
    fn set_account(&self, account: &str, value: &str) -> io::Result<()>;
    fn delete_account(&self, account: &str) -> io::Result<()>;
}

impl AccountKeyring for OsKeyring {
    fn get_account(&self, account: &str) -> io::Result<Get> {
        match keyring_entry(account).and_then(|entry| entry.get_password()) {
            Ok(secret) => Ok(Get::Found(secret)),
            Err(err) => get_from_classified(classify(err)),
        }
    }

    fn set_account(&self, account: &str, value: &str) -> io::Result<()> {
        let entry = keyring_entry(account).map_err(set_error)?;
        entry.set_password(value).map_err(set_error)
    }

    fn delete_account(&self, account: &str) -> io::Result<()> {
        match keyring_entry(account).and_then(|entry| entry.delete_credential()) {
            Ok(()) => Ok(()),
            Err(err) => get_from_classified(classify(err)).map(|_| ()),
        }
    }
}

fn slot_keyring_account(slot: &str) -> String {
    format!("{KEYRING_SLOT_PREFIX}{slot}")
}

pub fn set_key(dir: &Path, name: &str, secret: &str) -> io::Result<()> {
    set_key_in(dir, name, secret, store_mode()?, &OsKeyring)
}

pub fn remove_key(dir: &Path, name: &str) -> io::Result<bool> {
    remove_key_in(dir, name, store_mode()?, &OsKeyring)
}

pub fn has_key(dir: &Path, name: &str) -> io::Result<bool> {
    if is_oauth_slot(name) {
        return Ok(false);
    }
    has_key_in(dir, name, store_mode()?, &OsKeyring)
}

fn validate_entries_slots(entries: &BTreeMap<String, String>) -> io::Result<()> {
    for name in entries.keys() {
        ensure_api_key_slot_allowed(name)
            .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;
    }
    Ok(())
}

fn load_accounts_from(
    dir: &Path,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<BTreeMap<String, String>> {
    match mode {
        StoreMode::File => load_file(dir),
        StoreMode::Auto => match keyring.get_account(KEYRING_INDEX_ACCOUNT)? {
            Get::Found(raw) => {
                let slots = parse_index_slots(&raw)?;
                let mut entries = BTreeMap::new();
                for slot in slots {
                    if let Get::Found(secret) = keyring.get_account(&slot_keyring_account(&slot))? {
                        entries.insert(slot, secret);
                    }
                }
                // A keyring save removes the file, so an existing file is newer: it was saved
                // while the keyring was unavailable.
                entries.extend(load_file_beside_keyring(dir)?);
                Ok(entries)
            }
            Get::Missing => match keyring.get_account(KEYRING_ACCOUNT)? {
                Get::Found(raw) => {
                    let mut entries = parse_entries(&raw)?;
                    entries.extend(load_file_beside_keyring(dir)?);
                    Ok(entries)
                }
                Get::Missing | Get::Unavailable(_) => load_file(dir),
            },
            Get::Unavailable(_) => load_file(dir),
        },
    }
}

fn get_key_in(
    dir: &Path,
    name: &str,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<Option<String>> {
    if is_oauth_slot(name) {
        return Ok(None);
    }
    match mode {
        StoreMode::File => Ok(load_file(dir)?.get(name).filter(|v| !v.is_empty()).cloned()),
        StoreMode::Auto => match keyring.get_account(KEYRING_INDEX_ACCOUNT)? {
            Get::Found(raw) => {
                let slots = parse_index_slots(&raw)?;
                // As in `load_accounts_from`, a file entry is newer than the keyring.
                let mut file_entries = load_file_beside_keyring(dir)?;
                if let Some(secret) = file_entries.remove(name).filter(|v| !v.is_empty()) {
                    return Ok(Some(secret));
                }
                if !slots.contains(name) {
                    return Ok(None);
                }
                match keyring.get_account(&slot_keyring_account(name))? {
                    Get::Found(secret) if !secret.is_empty() => Ok(Some(secret)),
                    Get::Found(_) | Get::Missing | Get::Unavailable(_) => Ok(None),
                }
            }
            Get::Missing => match keyring.get_account(KEYRING_ACCOUNT)? {
                Get::Found(raw) => {
                    let mut entries = parse_entries(&raw)?;
                    entries.extend(load_file_beside_keyring(dir)?);
                    Ok(entries.remove(name).filter(|v| !v.is_empty()))
                }
                Get::Missing | Get::Unavailable(_) => {
                    Ok(load_file(dir)?.get(name).filter(|v| !v.is_empty()).cloned())
                }
            },
            Get::Unavailable(_) => Ok(load_file(dir)?.get(name).filter(|v| !v.is_empty()).cloned()),
        },
    }
}

fn has_key_in(
    dir: &Path,
    name: &str,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<bool> {
    if matches!(mode, StoreMode::Auto) {
        if let Get::Found(raw) = keyring.get_account(KEYRING_INDEX_ACCOUNT)? {
            let slots = parse_index_slots(&raw)?;
            return Ok(slots.contains(name) || load_file_beside_keyring(dir)?.contains_key(name));
        }
    }
    Ok(load_accounts_from(dir, mode, keyring)?.contains_key(name))
}

fn parse_index_slots(raw: &str) -> io::Result<std::collections::BTreeSet<String>> {
    serde_json::from_str(raw)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid credentials index"))
}

fn save_accounts_from(
    dir: &Path,
    entries: &BTreeMap<String, String>,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<()> {
    validate_entries_slots(entries)?;
    match mode {
        StoreMode::File => save_file(dir, entries),
        StoreMode::Auto => {
            // A save removes the file, so stop on one whose keys cannot be read.
            load_file(dir)?;
            let old_slots = match keyring.get_account(KEYRING_INDEX_ACCOUNT)? {
                Get::Found(raw) => parse_index_slots(&raw)?,
                Get::Missing => match keyring.get_account(KEYRING_ACCOUNT)? {
                    Get::Found(_) | Get::Missing => std::collections::BTreeSet::new(),
                    Get::Unavailable(err) => {
                        return save_or_fallback_unavailable(dir, entries, keyring, err);
                    }
                },
                Get::Unavailable(err) => {
                    return save_or_fallback_unavailable(dir, entries, keyring, err);
                }
            };

            for (slot, secret) in entries {
                match keyring.set_account(&slot_keyring_account(slot), secret) {
                    Ok(()) => {}
                    Err(err) if is_keyring_unavailable(&err) => return save_file(dir, entries),
                    Err(err) => return Err(err),
                }
            }

            let mut next_slots: std::collections::BTreeSet<String> =
                entries.keys().cloned().collect();
            let mut delete_slots = Vec::new();
            for old in old_slots {
                if !entries.contains_key(&old) {
                    match keyring.get_account(&slot_keyring_account(&old)) {
                        Ok(Get::Found(_)) | Ok(Get::Missing) => delete_slots.push(old),
                        Ok(Get::Unavailable(_)) | Err(_) => {
                            next_slots.insert(old);
                        }
                    }
                }
            }

            let index_payload = serde_json::to_string(&next_slots).map_err(io::Error::other)?;
            match keyring.set_account(KEYRING_INDEX_ACCOUNT, &index_payload) {
                Ok(()) => {}
                Err(err) if is_keyring_unavailable(&err) => return save_file(dir, entries),
                Err(err) => return Err(err),
            }
            for old in delete_slots {
                let _ = keyring.delete_account(&slot_keyring_account(&old));
            }
            let _ = keyring.delete_account(KEYRING_ACCOUNT);
            remove_if_present(&dir.join(CREDENTIALS_FILE))
        }
    }
}

fn keyring_globally_unavailable(
    keyring: &impl AccountKeyring,
    unavailable_err: io::Error,
) -> io::Result<()> {
    match keyring.get_account(KEYRING_PROBE_ACCOUNT)? {
        Get::Unavailable(_) => Ok(()),
        Get::Found(_) | Get::Missing => Err(unavailable_err),
    }
}

fn save_or_fallback_unavailable(
    dir: &Path,
    entries: &BTreeMap<String, String>,
    keyring: &impl AccountKeyring,
    unavailable_err: io::Error,
) -> io::Result<()> {
    keyring_globally_unavailable(keyring, unavailable_err)?;
    save_file(dir, entries)
}

fn set_key_in(
    dir: &Path,
    name: &str,
    secret: &str,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<()> {
    ensure_api_key_slot_allowed(name)
        .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;
    match mode {
        StoreMode::File => {
            let mut entries = load_file(dir)?;
            entries.insert(name.to_owned(), secret.to_owned());
            save_file(dir, &entries)
        }
        StoreMode::Auto => match keyring.get_account(KEYRING_INDEX_ACCOUNT)? {
            Get::Found(raw) => {
                let mut slots = parse_index_slots(&raw)?;
                // Merge any outage-saved file entries into the keyring before removing credentials.json.
                let file_entries = load_file(dir)?;
                let mut index_changed = false;
                for (k, v) in file_entries {
                    if k != name {
                        keyring.set_account(&slot_keyring_account(&k), &v)?;
                        index_changed |= slots.insert(k);
                    }
                }
                keyring.set_account(&slot_keyring_account(name), secret)?;
                let new_slot = slots.insert(name.to_owned());
                index_changed |= new_slot;
                if index_changed {
                    let index_payload = serde_json::to_string(&slots).map_err(io::Error::other)?;
                    if let Err(err) = keyring.set_account(KEYRING_INDEX_ACCOUNT, &index_payload) {
                        // The old index still lists an existing slot, so its key must stay.
                        if new_slot {
                            let _ = keyring.delete_account(&slot_keyring_account(name));
                        }
                        return Err(err);
                    }
                }
                let _ = keyring.delete_account(KEYRING_ACCOUNT);
                remove_if_present(&dir.join(CREDENTIALS_FILE))
            }
            Get::Missing => {
                let mut entries = load_accounts_from(dir, StoreMode::Auto, keyring)?;
                entries.insert(name.to_owned(), secret.to_owned());
                save_accounts_from(dir, &entries, StoreMode::Auto, keyring)
            }
            Get::Unavailable(err) => {
                keyring_globally_unavailable(keyring, err)?;
                let mut entries = load_file(dir)?;
                entries.insert(name.to_owned(), secret.to_owned());
                save_file(dir, &entries)
            }
        },
    }
}

fn remove_key_in(
    dir: &Path,
    name: &str,
    mode: StoreMode,
    keyring: &impl AccountKeyring,
) -> io::Result<bool> {
    match mode {
        StoreMode::File => {
            let mut entries = load_file(dir)?;
            let removed = entries.remove(name).is_some();
            if removed {
                save_file(dir, &entries)?;
            }
            Ok(removed)
        }
        StoreMode::Auto => match keyring.get_account(KEYRING_INDEX_ACCOUNT)? {
            Get::Found(raw) => {
                let mut slots = parse_index_slots(&raw)?;
                let mut removed = false;
                if slots.remove(name) {
                    let index_payload = serde_json::to_string(&slots).map_err(io::Error::other)?;
                    keyring.set_account(KEYRING_INDEX_ACCOUNT, &index_payload)?;
                    keyring.delete_account(&slot_keyring_account(name))?;
                    removed = true;
                }
                let mut file_entries = load_file(dir)?;
                if file_entries.remove(name).is_some() {
                    if file_entries.is_empty() {
                        remove_if_present(&dir.join(CREDENTIALS_FILE))?;
                    } else {
                        save_file(dir, &file_entries)?;
                    }
                    removed = true;
                }
                Ok(removed)
            }
            Get::Missing => {
                let mut entries = load_accounts_from(dir, StoreMode::Auto, keyring)?;
                let removed = entries.remove(name).is_some();
                if removed {
                    save_accounts_from(dir, &entries, StoreMode::Auto, keyring)?;
                }
                Ok(removed)
            }
            Get::Unavailable(_) => {
                let mut entries = load_file(dir)?;
                let removed = entries.remove(name).is_some();
                if removed {
                    save_file(dir, &entries)?;
                }
                Ok(removed)
            }
        },
    }
}

enum Classified {
    Missing,
    Unavailable(io::Error),
    Hard(io::Error),
}

fn classify(err: keyring::Error) -> Classified {
    match err {
        keyring::Error::NoEntry => Classified::Missing,
        keyring::Error::NoStorageAccess(inner) | keyring::Error::PlatformFailure(inner) => {
            Classified::Unavailable(keyring_unavailable(inner.to_string()))
        }
        keyring::Error::Ambiguous(_) => {
            Classified::Unavailable(keyring_unavailable("multiple keyring credentials match"))
        }
        keyring::Error::BadEncoding(_) => Classified::Hard(io::Error::new(
            io::ErrorKind::InvalidData,
            "keyring data is not UTF-8",
        )),
        other => Classified::Hard(io::Error::other(other.to_string())),
    }
}

fn get_from_classified(class: Classified) -> io::Result<Get> {
    match class {
        Classified::Missing => Ok(Get::Missing),
        Classified::Unavailable(err) => Ok(Get::Unavailable(err)),
        Classified::Hard(err) => Err(err),
    }
}

fn set_error(err: keyring::Error) -> io::Error {
    match classify(err) {
        Classified::Unavailable(err) | Classified::Hard(err) => err,
        Classified::Missing => io::Error::other("keyring reported no entry"),
    }
}

/// `Some((connector, alias))` when `name` is `connector:alias`.
/// Alias is `[A-Za-z0-9_-]+`. Plain names and anything else are `None`.
pub fn parse_slot(name: &str) -> Option<(&str, &str)> {
    let (base, alias) = name.split_once(':')?;
    if base.is_empty()
        || alias.is_empty()
        || alias.contains(':')
        || !alias
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some((base, alias))
}

pub fn is_oauth_slot(name: &str) -> bool {
    name.rsplit_once(':')
        .is_some_and(|(_, alias)| alias.eq_ignore_ascii_case("oauth"))
}

pub fn ensure_api_key_slot_allowed(name: &str) -> Result<(), String> {
    if is_oauth_slot(name) {
        let base = name.rsplit_once(':').map(|(b, _)| b).unwrap_or("");
        if base.is_empty() {
            return Err("slot suffix ':oauth' is reserved for OAuth logins".into());
        }
        return Err(format!(
            "slot '{name}' uses reserved ':oauth' suffix; run `devcode auth login {base} --oauth` or choose another alias"
        ));
    }
    Ok(())
}

pub fn connector_of(name: &str) -> &str {
    parse_slot(name).map(|(base, _)| base).unwrap_or(name)
}

fn slot_selects(slot: &str, connector: &str) -> bool {
    slot == connector || matches!(parse_slot(slot), Some((base, _)) if base == connector)
}

/// Map key `stored_key` reads for `connector`.
/// `active_slot` of `connector` or `connector:alias` selects that exact key.
pub fn selected_key<'a>(active_slot: Option<&'a str>, connector: &'a str) -> &'a str {
    match active_slot {
        Some(slot) if slot_selects(slot, connector) => slot,
        _ => connector,
    }
}

fn read_active_slot(dir: &Path) -> io::Result<Option<String>> {
    crate::settings::load_user_settings(dir)
        .map(|settings| settings.active_slot)
        .map_err(|err| io::Error::other(err.to_string()))
}

pub fn selected_slot_name(dir: &Path, connector: &str) -> io::Result<String> {
    let active = read_active_slot(dir)?;
    Ok(selected_key(active.as_deref(), connector).to_owned())
}

/// Key chosen by an explicit `auth switch` / `/connect` for this connector, if any.
/// Unreadable settings or credentials count as "no switch" so env keys keep working.
/// P10e: an explicit switch beats the environment; without one, env stays first.
pub fn switched_key(connector: &str) -> Option<String> {
    let dir = config_dir().ok()?;
    let root = std::env::current_dir().ok()?;
    ensure_outside_workspace(&root, &dir).ok()?;
    let active = read_active_slot(&dir).ok()??;
    if !slot_selects(&active, connector) {
        return None;
    }
    stored_key(&dir, connector).ok().flatten()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAuth {
    pub secret: String,
    pub bearer_oauth: bool,
}

#[derive(Clone)]
struct OAuthSource {
    dir: PathBuf,
    connector: String,
}

struct ProviderAuthState {
    secret: String,
    previous_secrets: Vec<String>,
    oauth: Option<OAuthSource>,
    oauth_logged_out: bool,
}

pub struct ProviderAuth {
    bearer_oauth: bool,
    state: std::sync::Mutex<ProviderAuthState>,
}

impl ProviderAuth {
    pub fn new(config: &crate::config::ProviderConfig) -> Result<Self, String> {
        let (resolved, oauth) = resolve_provider_auth_with_source(config)?;
        Ok(Self {
            bearer_oauth: resolved.bearer_oauth,
            state: std::sync::Mutex::new(ProviderAuthState {
                secret: resolved.secret,
                previous_secrets: Vec::new(),
                oauth,
                oauth_logged_out: false,
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(secret: impl Into<String>, bearer_oauth: bool) -> Self {
        Self {
            bearer_oauth,
            state: std::sync::Mutex::new(ProviderAuthState {
                secret: secret.into(),
                previous_secrets: Vec::new(),
                oauth: None,
                oauth_logged_out: false,
            }),
        }
    }

    pub fn is_oauth(&self) -> bool {
        self.bearer_oauth
    }

    fn record_previous_secret(guard: &mut ProviderAuthState, next_secret: &str) {
        if !guard.secret.is_empty()
            && guard.secret != next_secret
            && !guard.previous_secrets.contains(&guard.secret)
        {
            let old = guard.secret.clone();
            guard.previous_secrets.push(old);
        }
    }

    fn clear_cached_oauth(guard: &mut ProviderAuthState) {
        Self::record_previous_secret(guard, "");
        guard.secret.clear();
        guard.oauth = None;
        guard.oauth_logged_out = true;
    }

    /// Deleted/logged-out OAuth credentials are never recreated from cached state.
    pub fn current(&self) -> Result<ResolvedAuth, String> {
        let mut guard = self.state.lock().map_err(|e| e.to_string())?;
        if guard.oauth_logged_out {
            return Err("OAuth credentials were removed; run `devcode auth login --oauth`".into());
        }
        if let Some(source) = guard.oauth.clone() {
            let Some(on_store) = crate::auth::load_oauth_for(&source.dir, &source.connector)
                .map_err(|e| e.to_string())?
            else {
                Self::clear_cached_oauth(&mut guard);
                return Err(format!(
                    "{} OAuth credentials were removed; run `devcode auth login {} --oauth`",
                    source.connector, source.connector
                ));
            };
            let current = if crate::auth::is_expired_soon(on_store.expires_at) {
                crate::auth::force_refresh_oauth_for(&source.dir, &source.connector, &on_store)?
            } else {
                on_store
            };
            Self::record_previous_secret(&mut guard, &current.access_token);
            guard.secret = current.access_token;
        }
        Ok(ResolvedAuth {
            secret: guard.secret.clone(),
            bearer_oauth: self.bearer_oauth,
        })
    }

    /// Forces one OAuth refresh after HTTP 401 when `failed_secret` is still the active token.
    /// Deleted/logged-out OAuth credentials are never recreated from cached state.
    pub fn refresh_on_unauthorized(
        &self,
        failed_secret: &str,
    ) -> Result<Option<ResolvedAuth>, String> {
        if !self.bearer_oauth {
            return Ok(None);
        }
        let mut guard = self.state.lock().map_err(|e| e.to_string())?;
        if guard.oauth_logged_out {
            return Ok(None);
        }
        if !guard.secret.is_empty() && guard.secret != failed_secret {
            return Ok(Some(ResolvedAuth {
                secret: guard.secret.clone(),
                bearer_oauth: true,
            }));
        }
        let Some(source) = guard.oauth.clone() else {
            return Ok(None);
        };
        let Some(on_store) = crate::auth::load_oauth_for(&source.dir, &source.connector)
            .map_err(|e| e.to_string())?
        else {
            Self::clear_cached_oauth(&mut guard);
            return Ok(None);
        };
        let updated = if on_store.access_token != failed_secret
            && !crate::auth::is_expired_soon(on_store.expires_at)
        {
            on_store
        } else {
            crate::auth::force_refresh_oauth_for(&source.dir, &source.connector, &on_store)?
        };
        Self::record_previous_secret(&mut guard, &updated.access_token);
        guard.secret = updated.access_token;
        Ok(Some(ResolvedAuth {
            secret: guard.secret.clone(),
            bearer_oauth: true,
        }))
    }

    pub fn redact(&self, text: &str) -> String {
        let Ok(guard) = self.state.lock() else {
            return text.to_owned();
        };
        let mut out = text.to_owned();
        for secret in std::iter::once(&guard.secret).chain(&guard.previous_secrets) {
            if !redactable(secret).is_empty() {
                out = out.replace(secret, "[REDACTED]");
            }
        }
        out
    }
}

/// Returns `secret`, or an empty text when it is too short to redact. A placeholder such as `x`
/// is no secret, and its redaction would corrupt ordinary text.
pub(crate) fn redactable(secret: &str) -> &str {
    if secret.len() < 8 {
        ""
    } else {
        secret
    }
}

fn resolve_provider_auth_with_source(
    config: &crate::config::ProviderConfig,
) -> Result<(ResolvedAuth, Option<OAuthSource>), String> {
    if let Some(name) = config.connector.as_deref() {
        if let Ok(dir) = config_dir() {
            if let Ok(root) = std::env::current_dir() {
                if ensure_outside_workspace(&root, &dir).is_ok()
                    && read_active_slot(&dir).ok().flatten().as_deref()
                        == Some(crate::auth::oauth_slot(name).as_str())
                {
                    let stored = crate::auth::valid_oauth_for(&dir, name)?;
                    let oauth = stored.ok_or_else(|| {
                        format!("run `devcode auth login {name} --oauth` to sign in with OAuth")
                    })?;
                    return Ok((
                        ResolvedAuth {
                            secret: oauth.access_token.clone(),
                            bearer_oauth: true,
                        },
                        Some(OAuthSource {
                            dir,
                            connector: name.to_owned(),
                        }),
                    ));
                }
            }
        }
    }
    let key = if config.api_key_env.is_empty() {
        None
    } else {
        std::env::var(&config.api_key_env)
            .ok()
            .filter(|k| !k.is_empty())
    };
    let key = key.map(|env_key| {
        config
            .connector
            .as_deref()
            .and_then(switched_key)
            .unwrap_or(env_key)
    });
    if let Some(secret) = key {
        return Ok((
            ResolvedAuth {
                secret,
                bearer_oauth: false,
            },
            None,
        ));
    }
    if config.connector.is_none() && config.api_key_env.is_empty() {
        return Ok((
            ResolvedAuth {
                secret: String::new(),
                bearer_oauth: false,
            },
            None,
        ));
    }
    if let Some(name) = &config.connector {
        let dir = config_dir().map_err(|e| e.to_string())?;
        let root = std::env::current_dir().map_err(|e| e.to_string())?;
        ensure_outside_workspace(&root, &dir).map_err(|e| e.to_string())?;
        if let Some(stored) = stored_key(&dir, name)
            .map_err(|e| e.to_string())?
            .filter(|k| !k.is_empty())
        {
            return Ok((
                ResolvedAuth {
                    secret: stored,
                    bearer_oauth: false,
                },
                None,
            ));
        }
        if crate::auth::has_oauth_for(&dir, name) {
            if let Some(oauth) = crate::auth::valid_oauth_for(&dir, name)? {
                return Ok((
                    ResolvedAuth {
                        secret: oauth.access_token.clone(),
                        bearer_oauth: true,
                    },
                    Some(OAuthSource {
                        dir,
                        connector: name.clone(),
                    }),
                ));
            }
        }
        let label = selected_slot_name(&dir, name).map_err(|e| e.to_string())?;
        return Err(format!(
            "run `devcode auth login {label}` or set {}. To use another provider, pass --provider ({})",
            if config.api_key_env.is_empty() {
                "API_KEY_ENV"
            } else {
                &config.api_key_env
            },
            crate::config::PRESETS.map(|p| p.name).join(", ")
        ));
    }
    Err(format!(
        "run `devcode auth login NAME` or set {}",
        if config.api_key_env.is_empty() {
            "API_KEY_ENV"
        } else {
            &config.api_key_env
        }
    ))
}

/// When `active_slot` is `connector` or `connector:alias`, that exact entry is used
/// and a missing entry does not fall back to the plain key. Otherwise the plain key.
pub fn stored_key(dir: &Path, connector: &str) -> io::Result<Option<String>> {
    let active = read_active_slot(dir)?;
    let name = selected_key(active.as_deref(), connector);
    get_key_in(dir, name, store_mode()?, &OsKeyring)
}

/// Every provider secret in the environment and in the stores, longest first so that a secret
/// that contains a shorter one is replaced whole.
pub(crate) fn provider_secrets(config: &crate::config::Config) -> io::Result<Vec<String>> {
    let provider = config.provider.as_ref();
    let mut secrets: Vec<String> = crate::config::PRESETS
        .iter()
        .map(|preset| preset.api_key_env)
        .chain(provider.map(|p| p.api_key_env.as_str()))
        .filter(|name| !name.is_empty())
        .filter_map(|name| std::env::var(name).ok())
        .collect();
    if let Ok(dir) = config_dir() {
        secrets.extend(load(&dir)?.into_values());
        let mut slots = crate::auth::stored_oauth_slots(&dir);
        slots.extend(provider.and_then(|p| p.connector.as_deref().map(crate::auth::oauth_slot)));
        for slot in slots {
            let connector = connector_of(&slot);
            if !crate::auth::has_oauth_for(&dir, connector) {
                continue;
            }
            if let Some(oauth) = crate::auth::load_oauth_for(&dir, connector)? {
                secrets.push(oauth.access_token);
                secrets.extend(oauth.refresh_token);
                secrets.extend(oauth.client_secret);
            }
        }
    }
    secrets.retain(|secret| !redactable(secret).is_empty());
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    Ok(secrets)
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
    fn a_placeholder_key_is_not_redacted() {
        let text = "next index";
        assert_eq!(ProviderAuth::for_test("x", false).redact(text), text);
        let auth = ProviderAuth::for_test("long-key", false);
        assert_eq!(auth.redact("a long-key b"), "a [REDACTED] b");
    }
    use std::sync::Mutex;

    enum ScriptedGet {
        Found(String),
        Missing,
        Unavailable,
        Hard,
    }

    enum ScriptedSet {
        Ok,
        Unavailable,
        Hard,
    }

    struct ScriptedKeyring {
        get: Mutex<ScriptedGet>,
        set: ScriptedSet,
        sets: Mutex<Vec<(String, String)>>,
    }

    impl ScriptedKeyring {
        fn new(get: ScriptedGet, set: ScriptedSet) -> Self {
            Self {
                get: Mutex::new(get),
                set,
                sets: Mutex::new(Vec::new()),
            }
        }
    }

    impl AccountKeyring for ScriptedKeyring {
        fn get_account(&self, account: &str) -> io::Result<Get> {
            match &*self.get.lock().unwrap() {
                // The legacy blob: one account holds every key, and there is no index.
                ScriptedGet::Found(value) if account == KEYRING_ACCOUNT => {
                    Ok(Get::Found(value.clone()))
                }
                ScriptedGet::Found(_) | ScriptedGet::Missing => Ok(Get::Missing),
                ScriptedGet::Unavailable => {
                    Ok(Get::Unavailable(keyring_unavailable("keyring unavailable")))
                }
                ScriptedGet::Hard => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "keyring data is not UTF-8",
                )),
            }
        }

        fn set_account(&self, account: &str, value: &str) -> io::Result<()> {
            let set = (account.to_string(), value.to_string());
            self.sets.lock().unwrap().push(set);
            match self.set {
                ScriptedSet::Ok => Ok(()),
                ScriptedSet::Unavailable => Err(keyring_unavailable("keyring unavailable")),
                ScriptedSet::Hard => Err(io::Error::other("keyring rejected credential")),
            }
        }

        fn delete_account(&self, _account: &str) -> io::Result<()> {
            Ok(())
        }
    }

    struct PanicKeyring;

    impl AccountKeyring for PanicKeyring {
        fn get_account(&self, _account: &str) -> io::Result<Get> {
            panic!("file mode read the keyring");
        }

        fn set_account(&self, _account: &str, _value: &str) -> io::Result<()> {
            panic!("file mode wrote the keyring");
        }

        fn delete_account(&self, _account: &str) -> io::Result<()> {
            panic!("file mode changed the keyring");
        }
    }

    fn nim(value: &str) -> BTreeMap<String, String> {
        let mut entries = BTreeMap::new();
        entries.insert("nim".into(), value.into());
        entries
    }

    #[test]
    fn file_mode_never_calls_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let entries = nim("file-only");
        save_accounts_from(dir.path(), &entries, StoreMode::File, &PanicKeyring).unwrap();
        assert_eq!(
            load_accounts_from(dir.path(), StoreMode::File, &PanicKeyring).unwrap(),
            entries
        );
    }

    #[test]
    fn auto_set_ok_deletes_file() {
        let dir = tempfile::tempdir().unwrap();
        let entries = nim("kept-in-blob");
        save_file(dir.path(), &nim("stale-file")).unwrap();
        let blob = ScriptedKeyring::new(ScriptedGet::Missing, ScriptedSet::Ok);
        save_accounts_from(dir.path(), &entries, StoreMode::Auto, &blob).unwrap();
        assert!(!dir.path().join("credentials.json").exists());
        let stored = blob.sets.lock().unwrap();
        let pair = |account: &str, value: &str| (account.to_string(), value.to_string());
        assert_eq!(
            *stored,
            [
                pair("slot:nim", "kept-in-blob"),
                pair(KEYRING_INDEX_ACCOUNT, r#"["nim"]"#)
            ]
        );
    }

    #[test]
    fn auto_set_unavailable_writes_file() {
        let dir = tempfile::tempdir().unwrap();
        let entries = nim("file-fallback");
        let blob = ScriptedKeyring::new(ScriptedGet::Missing, ScriptedSet::Unavailable);
        save_accounts_from(dir.path(), &entries, StoreMode::Auto, &blob).unwrap();
        assert_eq!(load_file(dir.path()).unwrap(), entries);
        assert_eq!(blob.sets.lock().unwrap().len(), 1);
    }

    #[test]
    fn auto_set_hard_error_leaves_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let secret = "hard-set-secret-17ab";
        let blob = ScriptedKeyring::new(ScriptedGet::Missing, ScriptedSet::Hard);
        let err = save_accounts_from(dir.path(), &nim(secret), StoreMode::Auto, &blob).unwrap_err();
        assert!(!err.to_string().contains(secret));
        assert!(!dir.path().join("credentials.json").exists());
    }

    #[test]
    fn file_entry_beats_the_legacy_blob() {
        let dir = tempfile::tempdir().unwrap();
        save_file(dir.path(), &nim("from-file")).unwrap();
        let blob = ScriptedKeyring::new(
            ScriptedGet::Found(r#"{"nim":"from-keyring"}"#.into()),
            ScriptedSet::Ok,
        );
        assert_eq!(
            load_accounts_from(dir.path(), StoreMode::Auto, &blob).unwrap(),
            nim("from-file")
        );
        assert!(blob.sets.lock().unwrap().is_empty());
        assert_eq!(load_file(dir.path()).unwrap(), nim("from-file"));
    }

    #[test]
    fn oauth_file_beside_the_keyring_is_newer() {
        struct Stale;
        impl AccountKeyring for Stale {
            fn get_account(&self, _account: &str) -> io::Result<Get> {
                Ok(Get::Found(r#"{"access_token":"stale"}"#.into()))
            }
            fn set_account(&self, _account: &str, _value: &str) -> io::Result<()> {
                unreachable!()
            }
            fn delete_account(&self, _account: &str) -> io::Result<()> {
                unreachable!()
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let name = "oauth-gemini.json";
        let load = || {
            load_aux_secret_from(dir.path(), "oauth-gemini", name, StoreMode::Auto, &Stale)
                .unwrap()
                .unwrap()
        };
        assert!(load().contains("stale"));
        write_private(dir.path(), name, r#"{"access_token":"newer"}"#).unwrap();
        assert!(load().contains("newer"));
        // A damaged file must not hide the login in the keyring.
        for damaged in ["{", "{}", "null", r#"{"access_token":""}"#] {
            write_private(dir.path(), name, damaged).unwrap();
            assert!(load().contains("stale"), "{damaged}");
        }
    }

    #[test]
    fn missing_or_unavailable_returns_file_without_set() {
        let dir = tempfile::tempdir().unwrap();
        let entries = nim("from-file");
        save_file(dir.path(), &entries).unwrap();
        for scripted in [ScriptedGet::Missing, ScriptedGet::Unavailable] {
            let blob = ScriptedKeyring::new(scripted, ScriptedSet::Ok);
            assert_eq!(
                load_accounts_from(dir.path(), StoreMode::Auto, &blob).unwrap(),
                entries
            );
            assert!(blob.sets.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn found_bad_json_errors_without_file_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let secret = "bad-json-secret-44c1";
        let entries = nim("from-file");
        save_file(dir.path(), &entries).unwrap();
        let blob = ScriptedKeyring::new(ScriptedGet::Found(format!("{{{secret}")), ScriptedSet::Ok);
        let err = load_accounts_from(dir.path(), StoreMode::Auto, &blob).unwrap_err();
        assert!(!err.to_string().contains(secret));
        assert_eq!(load_file(dir.path()).unwrap(), entries);
        assert!(blob.sets.lock().unwrap().is_empty());
    }

    #[test]
    fn hard_get_does_not_fall_back_to_file() {
        let dir = tempfile::tempdir().unwrap();
        let entries = nim("from-file");
        save_file(dir.path(), &entries).unwrap();
        let blob = ScriptedKeyring::new(ScriptedGet::Hard, ScriptedSet::Ok);
        assert!(load_accounts_from(dir.path(), StoreMode::Auto, &blob).is_err());
        assert_eq!(load_file(dir.path()).unwrap(), entries);
        assert!(blob.sets.lock().unwrap().is_empty());
    }

    #[test]
    fn display_has_no_secret() {
        let secret = "display-secret-9f3a";
        let found = Get::Found(secret.to_string());
        assert!(!format!("{found:?}").contains(secret));

        let mode_err = parse_store_mode(Some(secret)).unwrap_err();
        assert!(!mode_err.to_string().contains(secret));

        let bytes = format!("\u{fffd}{secret}").into_bytes();
        let err = match classify(keyring::Error::BadEncoding(bytes)) {
            Classified::Hard(err) => err,
            Classified::Missing | Classified::Unavailable(_) => {
                panic!("bad encoding must be a hard error")
            }
        };
        assert!(!err.to_string().contains(secret));
        assert!(!format!("{err:?}").contains(secret));

        match classify(keyring::Error::Ambiguous(Vec::new())) {
            Classified::Unavailable(err) => {
                assert!(is_keyring_unavailable(&err));
                assert!(!err.to_string().contains("Entry is matched"));
                assert!(!err.to_string().contains(secret));
            }
            Classified::Missing | Classified::Hard(_) => panic!("ambiguous must be unavailable"),
        }
    }

    #[test]
    fn parse_slot_requires_one_alias() {
        assert_eq!(parse_slot("nim:work"), Some(("nim", "work")));
        assert_eq!(parse_slot("nim:Work_1-a"), Some(("nim", "Work_1-a")));
        assert_eq!(connector_of("nim:work"), "nim");
        assert_eq!(connector_of("custom-lab"), "custom-lab");
        assert_eq!(parse_slot("nim"), None);
        assert_eq!(parse_slot("nim:"), None);
        assert_eq!(parse_slot(":work"), None);
        assert_eq!(parse_slot("nim:work:extra"), None);
        assert_eq!(parse_slot("nim:bad alias"), None);
    }

    #[test]
    fn selected_key_matches_connector_slot_only() {
        assert_eq!(selected_key(None, "nim"), "nim");
        assert_eq!(selected_key(Some("nim"), "nim"), "nim");
        assert_eq!(selected_key(Some("nim:work"), "nim"), "nim:work");
        assert_eq!(selected_key(Some("gemini:work"), "nim"), "nim");
        assert_eq!(selected_key(Some("nim:work:extra"), "nim"), "nim");
        assert_eq!(selected_key(Some("nim:bad alias"), "nim"), "nim");
    }

    #[test]
    fn stored_key_reads_the_selected_slot_without_fallthrough() {
        std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
        let dir = tempfile::tempdir().unwrap();
        let mut entries = BTreeMap::new();
        entries.insert("nim".into(), "plain-secret".into());
        entries.insert("nim:work".into(), "slot-secret".into());
        save(dir.path(), &entries).unwrap();
        assert_eq!(
            stored_key(dir.path(), "nim").unwrap().as_deref(),
            Some("plain-secret")
        );

        crate::settings::save_user_settings(
            dir.path(),
            &crate::settings::UserSettings {
                active_slot: Some("nim:work".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(selected_slot_name(dir.path(), "nim").unwrap(), "nim:work");
        assert_eq!(
            stored_key(dir.path(), "nim").unwrap().as_deref(),
            Some("slot-secret")
        );

        entries.remove("nim:work");
        save(dir.path(), &entries).unwrap();
        assert_eq!(stored_key(dir.path(), "nim").unwrap(), None);

        crate::settings::save_user_settings(
            dir.path(),
            &crate::settings::UserSettings {
                active_slot: Some("gemini:work".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            stored_key(dir.path(), "nim").unwrap().as_deref(),
            Some("plain-secret")
        );
    }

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

    #[test]
    fn store_mode_defaults_to_file_and_requires_explicit_keyring_opt_in() {
        assert!(matches!(parse_store_mode(None).unwrap(), StoreMode::File));
        assert!(matches!(
            parse_store_mode(Some("file")).unwrap(),
            StoreMode::File
        ));
        assert!(matches!(
            parse_store_mode(Some("auto")).unwrap(),
            StoreMode::Auto
        ));
        assert!(parse_store_mode(Some("")).is_err());
        assert!(parse_store_mode(Some("keyring")).is_err());
    }

    #[test]
    fn per_account_keyring_stores_slots_separately_and_migrates_legacy_blob() {
        #[derive(Default)]
        struct MapKeyring {
            data: Mutex<BTreeMap<String, String>>,
        }
        impl AccountKeyring for MapKeyring {
            fn get_account(&self, account: &str) -> io::Result<Get> {
                Ok(match self.data.lock().unwrap().get(account).cloned() {
                    Some(v) => Get::Found(v),
                    None => Get::Missing,
                })
            }
            fn set_account(&self, account: &str, value: &str) -> io::Result<()> {
                self.data
                    .lock()
                    .unwrap()
                    .insert(account.to_string(), value.to_string());
                Ok(())
            }
            fn delete_account(&self, account: &str) -> io::Result<()> {
                self.data.lock().unwrap().remove(account);
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let kr = MapKeyring::default();
        kr.set_account(KEYRING_ACCOUNT, r#"{"nim":"legacy-secret"}"#)
            .unwrap();
        assert_eq!(
            load_accounts_from(dir.path(), StoreMode::Auto, &kr)
                .unwrap()
                .get("nim")
                .map(String::as_str),
            Some("legacy-secret")
        );

        let mut multi = BTreeMap::new();
        multi.insert("nim".into(), "nim-default-k".into());
        multi.insert("nim:work".into(), "nim-work-k".into());
        save_accounts_from(dir.path(), &multi, StoreMode::Auto, &kr).unwrap();
        {
            let map = kr.data.lock().unwrap();
            assert!(!map.contains_key(KEYRING_ACCOUNT));
            assert_eq!(
                map.get("slot:nim").map(String::as_str),
                Some("nim-default-k")
            );
            assert_eq!(
                map.get("slot:nim:work").map(String::as_str),
                Some("nim-work-k")
            );
        }
        assert_eq!(
            load_accounts_from(dir.path(), StoreMode::Auto, &kr).unwrap(),
            multi
        );

        multi.remove("nim:work");
        save_accounts_from(dir.path(), &multi, StoreMode::Auto, &kr).unwrap();
        assert!(!kr.data.lock().unwrap().contains_key("slot:nim:work"));
        assert_eq!(
            load_accounts_from(dir.path(), StoreMode::Auto, &kr).unwrap(),
            multi
        );
    }

    #[test]
    fn key_saved_during_keyring_outage_overrides_and_then_reaches_the_keyring() {
        #[derive(Default)]
        struct OutageKeyring {
            data: Mutex<BTreeMap<String, String>>,
            down: Mutex<bool>,
        }
        impl AccountKeyring for OutageKeyring {
            fn get_account(&self, account: &str) -> io::Result<Get> {
                if *self.down.lock().unwrap() {
                    return Ok(Get::Unavailable(keyring_unavailable("locked")));
                }
                Ok(match self.data.lock().unwrap().get(account).cloned() {
                    Some(v) => Get::Found(v),
                    None => Get::Missing,
                })
            }
            fn set_account(&self, account: &str, value: &str) -> io::Result<()> {
                if *self.down.lock().unwrap() {
                    return Err(keyring_unavailable("locked"));
                }
                let mut data = self.data.lock().unwrap();
                data.insert(account.to_string(), value.to_string());
                Ok(())
            }
            fn delete_account(&self, account: &str) -> io::Result<()> {
                self.data.lock().unwrap().remove(account);
                Ok(())
            }
        }

        let outage = |kr: &OutageKeyring, dir: &Path| {
            set_key_in(dir, "nim", "old", StoreMode::Auto, kr).unwrap();
            *kr.down.lock().unwrap() = true;
            set_key_in(dir, "nim", "new", StoreMode::Auto, kr).unwrap();
            set_key_in(dir, "xai", "only-file", StoreMode::Auto, kr).unwrap();
            *kr.down.lock().unwrap() = false;
        };
        let get = |kr: &OutageKeyring, dir: &Path, name: &str| {
            get_key_in(dir, name, StoreMode::Auto, kr).unwrap()
        };

        let dir = tempfile::tempdir().unwrap();
        let kr = OutageKeyring::default();
        outage(&kr, dir.path());
        assert_eq!(get(&kr, dir.path(), "nim").as_deref(), Some("new"));
        assert_eq!(get(&kr, dir.path(), "xai").as_deref(), Some("only-file"));
        assert!(has_key_in(dir.path(), "xai", StoreMode::Auto, &kr).unwrap());
        let loaded = load_accounts_from(dir.path(), StoreMode::Auto, &kr).unwrap();
        assert_eq!(loaded.get("nim").map(String::as_str), Some("new"));
        assert_eq!(loaded.get("xai").map(String::as_str), Some("only-file"));

        set_key_in(dir.path(), "openai", "third", StoreMode::Auto, &kr).unwrap();
        assert!(!dir.path().join("credentials.json").exists());
        assert_eq!(get(&kr, dir.path(), "nim").as_deref(), Some("new"));
        assert_eq!(get(&kr, dir.path(), "xai").as_deref(), Some("only-file"));

        // Logout removes the key from both stores and keeps other file entries.
        let dir = tempfile::tempdir().unwrap();
        let kr = OutageKeyring::default();
        outage(&kr, dir.path());
        assert!(remove_key_in(dir.path(), "nim", StoreMode::Auto, &kr).unwrap());
        assert_eq!(get(&kr, dir.path(), "nim"), None);
        assert!(!kr.data.lock().unwrap().contains_key("slot:nim"));
        assert!(!load_file(dir.path()).unwrap().contains_key("nim"));
        assert_eq!(get(&kr, dir.path(), "xai").as_deref(), Some("only-file"));
    }

    #[test]
    fn corrupt_file_does_not_block_keyring_reads() {
        struct FixedKeyring(BTreeMap<&'static str, &'static str>);
        impl AccountKeyring for FixedKeyring {
            fn get_account(&self, account: &str) -> io::Result<Get> {
                Ok(match self.0.get(account) {
                    Some(v) => Get::Found((*v).into()),
                    None => Get::Missing,
                })
            }
            fn set_account(&self, _account: &str, _value: &str) -> io::Result<()> {
                Ok(())
            }
            fn delete_account(&self, _account: &str) -> io::Result<()> {
                Ok(())
            }
        }
        for data in [
            [(KEYRING_INDEX_ACCOUNT, r#"["nim"]"#), ("slot:nim", "kept")].as_slice(),
            [(KEYRING_ACCOUNT, r#"{"nim":"kept"}"#)].as_slice(),
        ] {
            let kr = FixedKeyring(data.iter().copied().collect());
            let dir = tempfile::tempdir().unwrap();
            write_private(dir.path(), CREDENTIALS_FILE, "{broken").unwrap();
            let key = get_key_in(dir.path(), "nim", StoreMode::Auto, &kr).unwrap();
            assert_eq!(key.as_deref(), Some("kept"));
            assert!(has_key_in(dir.path(), "nim", StoreMode::Auto, &kr).unwrap());
            assert!(!has_key_in(dir.path(), "xai", StoreMode::Auto, &kr).unwrap());
            assert_eq!(
                load_accounts_from(dir.path(), StoreMode::Auto, &kr).unwrap(),
                nim("kept")
            );
            // A save removes the file, which could hold keys that only it has.
            set_key_in(dir.path(), "xai", "new", StoreMode::Auto, &kr).unwrap_err();
            let entries = nim("kept");
            save_accounts_from(dir.path(), &entries, StoreMode::Auto, &kr).unwrap_err();
            let raw = fs::read_to_string(dir.path().join(CREDENTIALS_FILE)).unwrap();
            assert_eq!(raw, "{broken");
        }
    }

    #[test]
    fn unavailable_keyring_slots_are_preserved_during_updates() {
        #[derive(Default)]
        struct PartialKeyring {
            data: Mutex<BTreeMap<String, String>>,
            unavailable: Mutex<std::collections::BTreeSet<String>>,
            deleted: Mutex<Vec<String>>,
        }
        impl AccountKeyring for PartialKeyring {
            fn get_account(&self, account: &str) -> io::Result<Get> {
                if self.unavailable.lock().unwrap().contains(account) {
                    return Ok(Get::Unavailable(keyring_unavailable("slot locked")));
                }
                Ok(match self.data.lock().unwrap().get(account).cloned() {
                    Some(v) => Get::Found(v),
                    None => Get::Missing,
                })
            }
            fn set_account(&self, account: &str, value: &str) -> io::Result<()> {
                self.data
                    .lock()
                    .unwrap()
                    .insert(account.to_string(), value.to_string());
                Ok(())
            }
            fn delete_account(&self, account: &str) -> io::Result<()> {
                self.deleted.lock().unwrap().push(account.to_string());
                self.data.lock().unwrap().remove(account);
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let kr = PartialKeyring::default();
        let mut initial = BTreeMap::new();
        initial.insert("nim".into(), "nim-secret".into());
        initial.insert("openai".into(), "openai-secret".into());
        save_accounts_from(dir.path(), &initial, StoreMode::Auto, &kr).unwrap();

        kr.unavailable.lock().unwrap().insert("slot:openai".into());

        set_key_in(dir.path(), "anthropic", "ant-secret", StoreMode::Auto, &kr).unwrap();
        let index: Vec<String> =
            serde_json::from_str(kr.data.lock().unwrap().get(KEYRING_INDEX_ACCOUNT).unwrap())
                .unwrap();
        assert_eq!(index, vec!["anthropic", "nim", "openai"]);

        assert!(remove_key_in(dir.path(), "nim", StoreMode::Auto, &kr).unwrap());
        let index: Vec<String> =
            serde_json::from_str(kr.data.lock().unwrap().get(KEYRING_INDEX_ACCOUNT).unwrap())
                .unwrap();
        assert_eq!(index, vec!["anthropic", "openai"]);
        assert!(!kr
            .deleted
            .lock()
            .unwrap()
            .contains(&"slot:openai".to_string()));

        // Bulk load+save (where load omits the unavailable slot) must ALSO preserve `openai`.
        let mut loaded = load_accounts_from(dir.path(), StoreMode::Auto, &kr).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(
            loaded.get("anthropic").map(String::as_str),
            Some("ant-secret")
        );
        loaded.insert("deepseek".into(), "ds-secret".into());
        save_accounts_from(dir.path(), &loaded, StoreMode::Auto, &kr).unwrap();
        let index: Vec<String> =
            serde_json::from_str(kr.data.lock().unwrap().get(KEYRING_INDEX_ACCOUNT).unwrap())
                .unwrap();
        assert_eq!(index, vec!["anthropic", "deepseek", "openai"]);
        assert!(!kr
            .deleted
            .lock()
            .unwrap()
            .contains(&"slot:openai".to_string()));

        // When the index itself is unavailable while keyring is reachable, fail BEFORE
        // writing any slot so neither an existing secret is overwritten nor an orphan created.
        kr.unavailable
            .lock()
            .unwrap()
            .insert(KEYRING_INDEX_ACCOUNT.into());
        let err = set_key_in(
            dir.path(),
            "anthropic",
            "overwrite-attempt",
            StoreMode::Auto,
            &kr,
        )
        .unwrap_err();
        assert!(is_keyring_unavailable(&err), "{err}");
        assert_eq!(
            kr.data
                .lock()
                .unwrap()
                .get("slot:anthropic")
                .map(String::as_str),
            Some("ant-secret")
        );
        let err = set_key_in(dir.path(), "xai", "xai-secret", StoreMode::Auto, &kr).unwrap_err();
        assert!(is_keyring_unavailable(&err), "{err}");
        assert!(
            !kr.data.lock().unwrap().contains_key("slot:xai"),
            "failed set_key must not leave an orphaned slot:xai entry"
        );
        let index: Vec<String> =
            serde_json::from_str(kr.data.lock().unwrap().get(KEYRING_INDEX_ACCOUNT).unwrap())
                .unwrap();
        assert_eq!(index, vec!["anthropic", "deepseek", "openai"]);

        // When the entire keyring is unavailable (probe also unavailable), fall back cleanly to file.
        kr.unavailable
            .lock()
            .unwrap()
            .insert(KEYRING_PROBE_ACCOUNT.into());
        set_key_in(dir.path(), "xai", "xai-file-fallback", StoreMode::Auto, &kr).unwrap();
        assert_eq!(
            load_file(dir.path())
                .unwrap()
                .get("xai")
                .map(String::as_str),
            Some("xai-file-fallback")
        );
        assert!(!kr.data.lock().unwrap().contains_key("slot:xai"));

        kr.unavailable.lock().unwrap().clear();
        let recovered = load_accounts_from(dir.path(), StoreMode::Auto, &kr).unwrap();
        assert_eq!(
            recovered.get("openai").map(String::as_str),
            Some("openai-secret")
        );
    }

    #[test]
    fn failed_index_write_keeps_the_key_of_an_existing_slot() {
        struct FullIndex(Mutex<BTreeMap<String, String>>);
        impl AccountKeyring for FullIndex {
            fn get_account(&self, account: &str) -> io::Result<Get> {
                Ok(match self.0.lock().unwrap().get(account).cloned() {
                    Some(value) => Get::Found(value),
                    None => Get::Missing,
                })
            }
            fn set_account(&self, account: &str, value: &str) -> io::Result<()> {
                if account == KEYRING_INDEX_ACCOUNT {
                    return Err(io::Error::other("index rejected"));
                }
                self.0.lock().unwrap().insert(account.into(), value.into());
                Ok(())
            }
            fn delete_account(&self, account: &str) -> io::Result<()> {
                self.0.lock().unwrap().remove(account);
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        // A key saved to the file during an outage makes the next save change the index.
        save_file(dir.path(), &BTreeMap::from([("xai".into(), "file".into())])).unwrap();
        let keyring = FullIndex(Mutex::new(BTreeMap::from([
            (KEYRING_INDEX_ACCOUNT.into(), r#"["nim"]"#.into()),
            ("slot:nim".into(), "old".into()),
        ])));
        set_key_in(dir.path(), "nim", "new", StoreMode::Auto, &keyring).unwrap_err();
        assert!(keyring.0.lock().unwrap().contains_key("slot:nim"));

        set_key_in(dir.path(), "openai", "new", StoreMode::Auto, &keyring).unwrap_err();
        assert!(!keyring.0.lock().unwrap().contains_key("slot:openai"));
    }

    #[test]
    fn oauth_suffix_is_reserved_against_api_key_collisions() {
        std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
        assert!(ensure_api_key_slot_allowed("nim:oauth").is_err());
        assert!(ensure_api_key_slot_allowed("gemini:OAuth").is_err());
        assert!(ensure_api_key_slot_allowed(":oauth").is_err());
        assert!(ensure_api_key_slot_allowed("nim:work").is_ok());

        let dir = tempfile::tempdir().unwrap();
        let mut entries = BTreeMap::new();
        entries.insert("nim:oauth".into(), "colliding-key".into());
        assert_eq!(
            save_file(dir.path(), &entries).err().map(|e| e.kind()),
            None
        );
        let err = save(dir.path(), &entries).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let err = set_key(dir.path(), "nim:oauth", "colliding-key").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        // Even with a legacy colliding entry on disk, `stored_key` ignores `:oauth` slots
        // and does not fall through to the plain `nim` key when `nim:oauth` is selected.
        entries.insert("nim".into(), "plain-key".into());
        save_file(dir.path(), &entries).unwrap();
        crate::settings::save_user_settings(
            dir.path(),
            &crate::settings::UserSettings {
                active_slot: Some("nim:oauth".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(stored_key(dir.path(), "nim").unwrap(), None);

        let lines =
            account_lines_with_oauth_slots(&entries, Some("nim:oauth"), &["nim:oauth".to_string()]);
        assert!(lines.iter().any(|l| l == "nim:oauth  stored (oauth) *"));
        assert!(!lines.iter().any(|l| l == "nim:oauth  stored *"));
    }
}
