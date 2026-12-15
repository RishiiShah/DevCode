use devcode::agent::anthropic::Anthropic;
use devcode::agent::model::{Model, Request};
use devcode::agent::openai_compat::OpenAiCompat;
use devcode::config::{Config, ProviderConfig, ProviderKind};
use devcode::credentials::{self, load};
use devcode::{load_user_settings, Profile, Session, UserSettings};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;

mod common;
use common::scripted_server;

const PLAIN: &str = "fake-plain-m22-aaa";
const WORK: &str = "fake-work-m22-bbb";
const ENV_KEY: &str = "fake-env-m22-ccc";
const CONNECT: &str = "fake-connect-m22-ddd";
const ENV_NAME: &str = "DEVCODE_M22_SLOT_KEY";

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

fn auth(root: &Path, dir: &Path, args: &[&str], input: Option<&str>) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root)
        .env("DEVCODE_CONFIG_DIR", dir)
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn assert_no_secrets(output: &std::process::Output) {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for secret in [PLAIN, WORK, ENV_KEY, CONNECT] {
        assert!(!text.contains(secret), "credential leaked:\n{text}");
    }
}

fn file_bytes(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

#[test]
fn auth_switch_selects_a_stored_slot_without_touching_the_provider() {
    let _guard = env_lock();
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let root = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    let settings = dir.join("settings.json");
    let creds = dir.join("credentials.json");

    let login_plain = auth(
        root.path(),
        &dir,
        &["auth", "login", "nim", "--with-stdin"],
        Some(&format!("{PLAIN}\n")),
    );
    assert!(
        login_plain.status.success(),
        "{}",
        String::from_utf8_lossy(&login_plain.stderr)
    );
    assert_no_secrets(&login_plain);
    let login_work = auth(
        root.path(),
        &dir,
        &["auth", "login", "nim:work", "--with-stdin"],
        Some(&format!("{WORK}\n")),
    );
    assert!(
        login_work.status.success(),
        "{}",
        String::from_utf8_lossy(&login_work.stderr)
    );
    assert_no_secrets(&login_work);
    let stored = load(&dir).unwrap();
    assert_eq!(stored.get("nim").map(String::as_str), Some(PLAIN));
    assert_eq!(stored.get("nim:work").map(String::as_str), Some(WORK));
    assert!(!settings.exists(), "login must not create active_slot");

    let creds_before = file_bytes(&creds).unwrap();
    let missing = auth(root.path(), &dir, &["auth", "switch", "nim:missing"], None);
    assert!(!missing.status.success());
    assert_no_secrets(&missing);
    assert_eq!(file_bytes(&creds).unwrap(), creds_before);
    assert!(!settings.exists(), "missing switch must not write settings");

    let switched = auth(root.path(), &dir, &["auth", "switch", "nim:work"], None);
    assert!(
        switched.status.success(),
        "{}",
        String::from_utf8_lossy(&switched.stderr)
    );
    assert_eq!(
        String::from_utf8(switched.stdout.clone()).unwrap().trim(),
        "active nim:work"
    );
    assert_no_secrets(&switched);
    let after_switch = load_user_settings(&dir).unwrap();
    assert_eq!(after_switch.active_slot.as_deref(), Some("nim:work"));
    assert!(after_switch.provider.is_none());
    assert_eq!(file_bytes(&creds).unwrap(), creds_before);

    let listed = auth(root.path(), &dir, &["auth", "list"], None);
    assert!(listed.status.success());
    assert_no_secrets(&listed);
    let list = String::from_utf8(listed.stdout).unwrap();
    assert!(
        list.lines()
            .any(|line| line.starts_with("nim:work  stored") && line.contains('*')),
        "{list}"
    );
    assert!(
        list.lines()
            .any(|line| line.starts_with("nim ") && !line.contains('*')),
        "{list}"
    );

    let settings_before_missing = file_bytes(&settings).unwrap();
    let missing_again = auth(root.path(), &dir, &["auth", "switch", "nim:missing"], None);
    assert!(!missing_again.status.success());
    assert_no_secrets(&missing_again);
    assert_eq!(file_bytes(&creds).unwrap(), creds_before);
    assert_eq!(file_bytes(&settings).unwrap(), settings_before_missing);

    let relogin = auth(
        root.path(),
        &dir,
        &["auth", "login", "nim:work", "--with-stdin"],
        Some(&format!("{WORK}\n")),
    );
    assert!(
        relogin.status.success(),
        "{}",
        String::from_utf8_lossy(&relogin.stderr)
    );
    assert_no_secrets(&relogin);
    assert_eq!(
        load_user_settings(&dir).unwrap().active_slot.as_deref(),
        Some("nim:work")
    );
    assert!(load_user_settings(&dir).unwrap().provider.is_none());

    let logout_plain = auth(root.path(), &dir, &["auth", "logout", "nim"], None);
    assert!(logout_plain.status.success());
    assert_no_secrets(&logout_plain);
    assert!(!load(&dir).unwrap().contains_key("nim"));
    assert_eq!(
        load(&dir).unwrap().get("nim:work").map(String::as_str),
        Some(WORK)
    );
    assert_eq!(
        load_user_settings(&dir).unwrap().active_slot.as_deref(),
        Some("nim:work")
    );

    let logout_active = auth(root.path(), &dir, &["auth", "logout", "nim:work"], None);
    assert!(logout_active.status.success());
    assert_no_secrets(&logout_active);
    assert!(!load(&dir).unwrap().contains_key("nim:work"));
    assert!(load_user_settings(&dir).unwrap().active_slot.is_none());
    assert!(load_user_settings(&dir).unwrap().provider.is_none());
}

fn provider(url: &str) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::OpenaiCompat,
        base_url: url.into(),
        api_key_env: ENV_NAME.into(),
        connector: Some("nim".into()),
        model: "model".into(),
        context_window: 1000,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    }
}

fn bearer(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).to_ascii_lowercase()
}

fn oauth_provider(kind: ProviderKind, connector: &str, url: &str) -> ProviderConfig {
    ProviderConfig {
        kind,
        connector: Some(connector.into()),
        api_key_env: String::new(),
        ..provider(url)
    }
}

fn seed_oauth(dir: &Path, connector: &str, token: &str, token_url: &str) {
    devcode::auth::save_oauth_for(
        dir,
        connector,
        &devcode::auth::StoredOAuth {
            access_token: token.into(),
            refresh_token: Some(format!("{token}-ref")),
            expires_at: Some(u64::MAX / 2),
            client_id: Some("client".into()),
            token_url: Some(token_url.into()),
            ..Default::default()
        },
    )
    .unwrap();
}

fn file_store() -> (tempfile::TempDir, std::path::PathBuf) {
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &dir);
    (storage, dir)
}

#[test]
fn openai_compat_bearer_uses_the_active_slot_even_when_env_is_set() {
    let _guard = env_lock();
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    std::env::remove_var(ENV_NAME);
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &dir);

    let mut entries = BTreeMap::new();
    entries.insert("nim".into(), PLAIN.into());
    credentials::save(&dir, &entries).unwrap();
    devcode::save_user_settings(
        &dir,
        &UserSettings {
            active_slot: Some("nim:work".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let missing = match OpenAiCompat::new(provider("http://127.0.0.1:9")) {
        Err(err) => err.to_string(),
        Ok(_) => panic!("missing slot key should fail"),
    };
    assert!(missing.contains("nim:work"), "{missing}");
    assert!(!missing.contains(PLAIN));
    assert!(!missing.contains(WORK));
    let mut anthropic = provider("http://127.0.0.1:9");
    anthropic.kind = ProviderKind::Anthropic;
    let anthropic_missing = match Anthropic::new(anthropic) {
        Err(err) => err.to_string(),
        Ok(_) => panic!("missing slot key should fail"),
    };
    assert!(
        anthropic_missing.contains("nim:work"),
        "{anthropic_missing}"
    );
    assert!(!anthropic_missing.contains(PLAIN));

    entries.insert("nim:work".into(), WORK.into());
    credentials::save(&dir, &entries).unwrap();
    let (url, requests) = scripted_server(vec![
        (200, r#"{"choices":[{"message":{"content":"ok"}}]}"#.into()),
        (200, r#"{"choices":[{"message":{"content":"ok"}}]}"#.into()),
    ]);
    let request = Request {
        system_prompt: String::new(),
        messages: vec![],
        tools: vec![],
    };
    OpenAiCompat::new(provider(&url))
        .unwrap()
        .complete(&request)
        .unwrap();
    std::env::set_var(ENV_NAME, ENV_KEY);
    OpenAiCompat::new(provider(&url))
        .unwrap()
        .complete(&request)
        .unwrap();
    std::env::remove_var(ENV_NAME);

    let recorded = requests.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    let work_headers = bearer(&recorded[0]);
    let env_headers = bearer(&recorded[1]);
    assert!(work_headers.contains(&format!("authorization: bearer {WORK}")));
    assert!(!work_headers.contains(PLAIN));
    assert!(!work_headers.contains(ENV_KEY));
    // P10e: an explicit switch beats the environment.
    assert!(env_headers.contains(&format!("authorization: bearer {WORK}")));
    assert!(!env_headers.contains(ENV_KEY));
    assert!(!env_headers.contains(PLAIN));
}

#[test]
fn connect_named_slot_stores_the_key_and_selects_the_base_connector() {
    let _guard = env_lock();
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let root = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &dir);
    let mut session = Session::new(
        root.path().to_path_buf(),
        Config {
            provider: Some(ProviderConfig {
                kind: ProviderKind::OpenaiCompat,
                base_url: "http://127.0.0.1:9".into(),
                api_key_env: String::new(),
                connector: Some("gemini".into()),
                model: "fake".into(),
                context_window: 1000,
                max_rpm: None,
                extra_body: Default::default(),
                pricing: None,
                capabilities: None,
            }),
            ..Default::default()
        },
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(vec![])),
        devcode::agent::ToolRegistry::new(),
    );
    session
        .connect_with(Some("nim:work"), true, || Ok(CONNECT.into()))
        .unwrap();
    let stored = load(&dir).unwrap();
    assert_eq!(stored.get("nim:work").map(String::as_str), Some(CONNECT));
    assert!(!stored.contains_key("nim"));
    let settings = load_user_settings(&dir).unwrap();
    assert_eq!(settings.active_slot.as_deref(), Some("nim:work"));
    assert_eq!(
        settings
            .provider
            .as_ref()
            .and_then(|provider| provider.connector.as_deref()),
        Some("nim")
    );
}

#[test]
fn plain_connect_clears_a_shadowing_slot_and_bare_connect_follows_the_slot() {
    let _guard = env_lock();
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let root = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &dir);
    let mut session = Session::new(
        root.path().to_path_buf(),
        Config {
            provider: Some(ProviderConfig {
                kind: ProviderKind::OpenaiCompat,
                base_url: "http://127.0.0.1:9".into(),
                api_key_env: String::new(),
                connector: Some("nim".into()),
                model: "fake".into(),
                context_window: 1000,
                max_rpm: None,
                extra_body: Default::default(),
                pricing: None,
                capabilities: None,
            }),
            ..Default::default()
        },
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(vec![])),
        devcode::agent::ToolRegistry::new(),
    );
    session
        .connect_with(Some("nim:work"), true, || Ok("work-key".into()))
        .unwrap();
    // Bare /connect refreshes the selected slot, not the plain key.
    session
        .connect_with(None, true, || Ok("work-key-2".into()))
        .unwrap();
    let stored = load(&dir).unwrap();
    assert_eq!(
        stored.get("nim:work").map(String::as_str),
        Some("work-key-2")
    );
    assert!(!stored.contains_key("nim"));
    // Plain /connect nim saves the default key and drops the shadowing slot selection.
    session
        .connect_with(Some("nim"), true, || Ok("plain-key".into()))
        .unwrap();
    assert_eq!(
        load_user_settings(&dir).unwrap().active_slot.as_deref(),
        None
    );
    assert_eq!(
        devcode::credentials::stored_key(&dir, "nim")
            .unwrap()
            .as_deref(),
        Some("plain-key")
    );
    assert!(session.has_stored_key("nim"));
}

#[test]
fn env_still_beats_stored_when_nothing_was_switched() {
    let _guard = env_lock();
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &dir);
    let mut entries = BTreeMap::new();
    entries.insert("nim".into(), PLAIN.into());
    entries.insert("nim:work".into(), WORK.into());
    credentials::save(&dir, &entries).unwrap();
    std::env::set_var(ENV_NAME, ENV_KEY);
    let (url, requests) = scripted_server(vec![(
        200,
        r#"{"choices":[{"message":{"content":"ok"}}]}"#.into(),
    )]);
    let request = Request {
        system_prompt: String::new(),
        messages: vec![],
        tools: vec![],
    };
    OpenAiCompat::new(provider(&url))
        .unwrap()
        .complete(&request)
        .unwrap();
    std::env::remove_var(ENV_NAME);
    let recorded = requests.lock().unwrap();
    let headers = bearer(&recorded[0]);
    assert!(headers.contains(&format!("authorization: bearer {ENV_KEY}")));
    assert!(!headers.contains(WORK));
    assert!(!headers.contains(PLAIN));
}

#[test]
fn connections_marks_current_provider_not_stale_other_provider_slot() {
    let _guard = env_lock();
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let root = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &dir);

    let mut entries = BTreeMap::new();
    entries.insert("nim".into(), PLAIN.into());
    entries.insert("nim:work".into(), WORK.into());
    entries.insert("gemini".into(), "fake-gemini-m22".into());
    credentials::save(&dir, &entries).unwrap();

    devcode::save_user_settings(
        &dir,
        &UserSettings {
            active_slot: Some("nim:work".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let mut session = Session::new(
        root.path().to_path_buf(),
        Config {
            provider: Some(provider("http://127.0.0.1:9")),
            ..Default::default()
        },
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(vec![])),
        devcode::agent::ToolRegistry::new(),
    );
    let nim_lines = session.connections().unwrap();
    assert!(
        nim_lines
            .iter()
            .any(|l| l.starts_with("nim:work ") && l.contains('*')),
        "{nim_lines:?}"
    );

    session.set_provider("gemini").unwrap();
    let gemini_lines = session.connections().unwrap();
    assert!(
        gemini_lines
            .iter()
            .any(|l| l.starts_with("gemini ") && l.contains('*')),
        "{gemini_lines:?}"
    );
    assert!(
        !gemini_lines
            .iter()
            .any(|l| l.starts_with("nim:work ") && l.contains('*')),
        "{gemini_lines:?}"
    );
}

#[test]
fn reserved_oauth_slot_cannot_be_written_as_api_key_and_rejects_missing_oauth() {
    let _guard = env_lock();
    let (_storage, dir) = file_store();
    let root = tempfile::tempdir().unwrap();

    let login = auth(
        root.path(),
        &dir,
        &["auth", "login", "nim:oauth", "--with-stdin"],
        Some("should-be-rejected\n"),
    );
    assert!(!login.status.success());
    let stderr = String::from_utf8_lossy(&login.stderr);
    assert!(stderr.contains(":oauth"), "{stderr}");
    assert!(!dir.join("credentials.json").exists());

    let mut session = Session::new(
        root.path().to_path_buf(),
        Config {
            provider: Some(provider("http://127.0.0.1:9")),
            ..Default::default()
        },
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(vec![])),
        devcode::agent::ToolRegistry::new(),
    );
    let mut read_called = false;
    let err = session
        .connect_with(Some("nim:oauth"), true, || {
            read_called = true;
            Ok("nope".into())
        })
        .unwrap_err();
    assert!(!read_called);
    assert!(err.to_string().contains(":oauth"), "{err}");

    // A legacy api-key entry under :oauth must not count as an OAuth grant.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("credentials.json"), r#"{"nim:oauth":"bogus"}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            dir.join("credentials.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let switch = auth(root.path(), &dir, &["auth", "switch", "nim:oauth"], None);
    assert!(!switch.status.success());
}

#[test]
fn anthropic_and_openai_compat_refresh_oauth_on_expiry_and_401() {
    let _guard = env_lock();
    let (_storage, dir) = file_store();
    let (token_url, _) = scripted_server(vec![
        (
            200,
            r#"{"access_token":"ant-401","refresh_token":"r","expires_in":10}"#.into(),
        ),
        (
            200,
            r#"{"access_token":"ant-exp","refresh_token":"r","expires_in":3600}"#.into(),
        ),
        (
            200,
            r#"{"access_token":"oai-401","refresh_token":"r","expires_in":3600}"#.into(),
        ),
        (
            200,
            r#"{"access_token":"oai-models","refresh_token":"r","expires_in":3600}"#.into(),
        ),
    ]);
    let req = Request {
        system_prompt: String::new(),
        messages: vec![devcode::agent::Message::user("hi")],
        tools: vec![],
    };
    let ant_ok =
        r#"{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#;

    seed_oauth(&dir, "anthropic", "ant-1", &token_url);
    let (ant_url, ant_reqs) = scripted_server(vec![
        (401, "{}".into()),
        (200, ant_ok.into()),
        (200, ant_ok.into()),
    ]);
    let ant = Anthropic::new(oauth_provider(
        ProviderKind::Anthropic,
        "anthropic",
        &ant_url,
    ))
    .unwrap();
    ant.complete(&req).unwrap();
    // The 401 refresh granted expires_in=10, so the next call refreshes first.
    ant.complete(&req).unwrap();
    let recorded = ant_reqs.lock().unwrap();
    for (raw, token) in recorded.iter().zip(["ant-1", "ant-401", "ant-exp"]) {
        assert!(bearer(raw).contains(&format!("authorization: bearer {token}")));
    }
    assert_eq!(
        devcode::auth::load_oauth_for(&dir, "anthropic")
            .unwrap()
            .unwrap()
            .access_token,
        "ant-exp"
    );

    seed_oauth(&dir, "openai", "oai-1", &token_url);
    let (oai_url, oai_reqs) = scripted_server(vec![
        (401, "{}".into()),
        (200, r#"{"choices":[{"message":{"content":"ok"}}]}"#.into()),
        (401, "{}".into()),
        (200, r#"{"data":[{"id":"gpt-test"}]}"#.into()),
    ]);
    let oai = OpenAiCompat::new(oauth_provider(
        ProviderKind::OpenaiCompat,
        "openai",
        &oai_url,
    ))
    .unwrap();
    oai.complete(&req).unwrap();
    assert_eq!(oai.list_models().unwrap(), vec!["gpt-test"]);
    let recorded = oai_reqs.lock().unwrap();
    for (raw, token) in recorded
        .iter()
        .zip(["oai-1", "oai-401", "oai-401", "oai-models"])
    {
        assert!(bearer(raw).contains(&format!("authorization: bearer {token}")));
    }
}

#[test]
fn active_session_never_refreshes_or_recreates_oauth_after_logout() {
    use devcode::auth::{delete_oauth_for, has_oauth_for};

    let _guard = env_lock();
    let (_storage, dir) = file_store();
    let (token_url, token_reqs) = scripted_server(vec![]);

    seed_oauth(&dir, "anthropic", "ant-live", &token_url);
    let (ant_url, ant_reqs) = scripted_server(vec![]);
    let ant = Anthropic::new(oauth_provider(
        ProviderKind::Anthropic,
        "anthropic",
        &ant_url,
    ))
    .unwrap();
    delete_oauth_for(&dir, "anthropic").unwrap();
    let req = Request {
        system_prompt: String::new(),
        messages: vec![devcode::agent::Message::user("after logout")],
        tools: vec![],
    };
    assert!(ant.complete(&req).is_err());
    assert!(!has_oauth_for(&dir, "anthropic"));
    assert!(ant_reqs.lock().unwrap().is_empty());

    // Logout between current() and a 401 refresh must not resurrect the grant.
    seed_oauth(&dir, "openai", "oai-live", &token_url);
    let auth = devcode::credentials::ProviderAuth::new(&oauth_provider(
        ProviderKind::OpenaiCompat,
        "openai",
        "http://127.0.0.1:9",
    ))
    .unwrap();
    let active = auth.current().unwrap();
    delete_oauth_for(&dir, "openai").unwrap();
    assert!(auth
        .refresh_on_unauthorized(&active.secret)
        .unwrap()
        .is_none());
    assert!(!has_oauth_for(&dir, "openai"));
    assert!(token_reqs.lock().unwrap().is_empty());
}
