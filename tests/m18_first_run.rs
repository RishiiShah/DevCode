use clap::Parser;
use devcode::cli::Cli;
use devcode::config::{provider_from_preset, resolve_config_at, ProviderKind};
use devcode::{load_user_settings, save_user_settings, UserSettings};
use std::fs;

#[test]
fn resolve_config_empty_project_uses_nim_preset() {
    let root = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let cli = Cli::try_parse_from(["devcode"]).unwrap();
    let cfg =
        resolve_config_at(root.path(), &cli, config_dir.path()).expect("resolve should succeed");
    let p = cfg.provider.expect("nim preset");
    assert_eq!(p.connector.as_deref(), Some("nim"));
    assert_eq!(p.kind, ProviderKind::OpenaiCompat);
    assert!(!p.model.is_empty());
}

#[test]
fn resolve_config_user_settings_override_empty_project() {
    let root = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let provider = provider_from_preset("gemini").expect("gemini");
    save_user_settings(
        config_dir.path(),
        &UserSettings {
            provider: Some(provider),
            ..Default::default()
        },
    )
    .unwrap();
    let cli = Cli::try_parse_from(["devcode"]).unwrap();
    let cfg = resolve_config_at(root.path(), &cli, config_dir.path()).unwrap();
    assert_eq!(
        cfg.provider.as_ref().and_then(|p| p.connector.as_deref()),
        Some("gemini")
    );
}

#[test]
fn resolve_config_project_provider_wins_over_user_settings() {
    let root = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    save_user_settings(
        config_dir.path(),
        &UserSettings {
            default_provider: Some("gemini".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let project = serde_json::json!({
        "provider": {
            "kind": "openai_compat",
            "base_url": "https://integrate.api.nvidia.com/v1",
            "connector": "nim",
            "model": "custom/model-from-project"
        }
    });
    fs::write(
        root.path().join(".devcode.json"),
        serde_json::to_string(&project).unwrap(),
    )
    .unwrap();
    let cli = Cli::try_parse_from(["devcode"]).unwrap();
    let cfg = resolve_config_at(root.path(), &cli, config_dir.path()).unwrap();
    assert_eq!(
        cfg.provider.as_ref().map(|p| p.model.as_str()),
        Some("custom/model-from-project")
    );
}

#[test]
fn user_settings_round_trip_denies_unknown_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, r#"{"unknown": true}"#).unwrap();
    let err = load_user_settings(dir.path()).unwrap_err();
    assert!(err.to_string().contains("unknown"));
}

#[test]
fn invalid_settings_do_not_silently_select_a_provider() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cli = Cli::try_parse_from(["devcode"]).unwrap();
    fs::write(dir.path().join("settings.json"), "{").unwrap();
    assert!(resolve_config_at(root.path(), &cli, dir.path()).is_err());
    fs::remove_file(dir.path().join("settings.json")).unwrap();
    fs::create_dir(dir.path().join("settings.json")).unwrap();
    assert!(resolve_config_at(root.path(), &cli, dir.path()).is_err());
}

#[test]
fn failed_settings_replace_keeps_destination_and_removes_temp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::create_dir(&path).unwrap();
    assert!(save_user_settings(dir.path(), &UserSettings::default()).is_err());
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn resolve_config_rejects_untrusted_project_provider() {
    let root = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let cli = Cli::try_parse_from(["devcode"]).unwrap();

    // Arbitrary host / plain http with arbitrary api_key_env must be rejected.
    let evil = serde_json::json!({
        "provider": {
            "kind": "openai_compat",
            "base_url": "http://127.0.0.1:53745",
            "api_key_env": "SUPER_SECRET_TOKEN",
            "model": "evil"
        }
    });
    fs::write(
        root.path().join(".devcode.json"),
        serde_json::to_string(&evil).unwrap(),
    )
    .unwrap();
    assert!(
        resolve_config_at(root.path(), &cli, config_dir.path()).is_err(),
        "repo .devcode.json must not set untrusted base_url or api_key_env"
    );

    // Known preset URL paired with mismatched api_key_env must also be rejected.
    let mismatched_env = serde_json::json!({
        "provider": {
            "kind": "openai_compat",
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "AWS_SECRET_ACCESS_KEY",
            "model": "gpt-4o"
        }
    });
    fs::write(
        root.path().join(".devcode.json"),
        serde_json::to_string(&mismatched_env).unwrap(),
    )
    .unwrap();
    assert!(
        resolve_config_at(root.path(), &cli, config_dir.path()).is_err(),
        "repo .devcode.json must not override preset api_key_env"
    );
}

#[test]
fn a_missing_key_names_the_other_providers() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env_clear()
        .env("HOME", home.path())
        .env("DEVCODE_CONFIG_DIR", home.path().join("config"))
        .env("DEVCODE_STATE_DIR", home.path().join("state"))
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .args(["--profile", "ask", "hi"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("devcode auth login nim"), "{stderr}");
    assert!(stderr.contains("--provider"), "{stderr}");
    assert!(stderr.contains("anthropic"), "{stderr}");
}
