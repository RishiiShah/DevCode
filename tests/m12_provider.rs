mod common;

use common::scripted_server;
use devcode::agent::openai_compat::OpenAiCompat;
use devcode::agent::{Model, Request};
use devcode::config::{ProviderConfig, ProviderKind};
use devcode::credentials::save;
use std::collections::BTreeMap;

fn config(url: String) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::OpenaiCompat,
        base_url: url,
        api_key_env: "M12_FAKE_PROVIDER_KEY".into(),
        connector: Some("nim".into()),
        model: "fake".into(),
        context_window: 1000,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    }
}
fn request() -> Request {
    Request {
        system_prompt: String::new(),
        messages: vec![],
        tools: vec![],
    }
}
fn rejected_with(key: &str) -> (String, String) {
    let (url, requests) = scripted_server(vec![(401, format!("bad {key}"))]);
    let error = OpenAiCompat::new(config(url))
        .unwrap()
        .complete(&request())
        .unwrap_err()
        .to_string();
    let sent = String::from_utf8_lossy(&requests.lock().unwrap()[0]).into_owned();
    (error, sent)
}
#[test]
fn resolution_and_401_redaction() {
    std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
    let temp = tempfile::tempdir().unwrap();
    let config_dir = temp.path().join("config");
    std::env::set_var("DEVCODE_CONFIG_DIR", &config_dir);
    let stored = "stored-fake-secret-123";
    let environment = "env-fake-secret-456";
    let mut entries = BTreeMap::new();
    entries.insert("nim".into(), stored.into());
    save(&config_dir, &entries).unwrap();
    std::env::set_var("M12_FAKE_PROVIDER_KEY", environment);
    let (error, sent) = rejected_with(environment);
    assert!(!error.contains(environment));
    assert!(error.contains("[REDACTED]"));
    assert!(sent.contains(&format!("Bearer {environment}")));
    std::env::remove_var("M12_FAKE_PROVIDER_KEY");
    let (error, sent) = rejected_with(stored);
    assert!(!error.contains(stored));
    assert!(sent.contains(&format!("Bearer {stored}")));
    save(&config_dir, &BTreeMap::new()).unwrap();
    let missing = match OpenAiCompat::new(config("http://localhost".into())) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("missing key accepted"),
    };
    assert!(missing.contains("devcode auth login nim"));
    assert!(missing.contains("M12_FAKE_PROVIDER_KEY"));
    let mut anonymous = config("http://localhost".into());
    anonymous.api_key_env.clear();
    anonymous.connector = None;
    assert!(OpenAiCompat::new(anonymous).is_ok());
}
