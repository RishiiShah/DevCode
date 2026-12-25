use devcode::auth::{
    authorize_url_for, login_oauth_device, login_oauth_with_redirect, oauth_file, save_oauth,
    valid_gemini_oauth, DeviceCodePrompt, LoopbackServer, OAuthClient, OAuthOverrides, Pkce,
    StoredOAuth,
};
use devcode::credentials::{load, save};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

mod common;
use common::scripted_server;

fn pkce() -> Pkce {
    Pkce {
        verifier: "verifier-test".into(),
        challenge: "challenge-test".into(),
        state: "state-test".into(),
    }
}

fn gemini_client(token_url: &str, device_auth_url: Option<&str>) -> OAuthClient {
    let overrides = OAuthOverrides {
        token_url: Some(token_url.into()),
        device_auth_url: device_auth_url.map(str::to_owned),
        ..Default::default()
    };
    OAuthClient::for_connector("gemini", &overrides).unwrap()
}

fn login_gemini(dir: &std::path::Path, code: &str, token_url: &str) -> Result<(), String> {
    let client = gemini_client(token_url, None);
    login_oauth_with_redirect(dir, "gemini", code, &pkce(), &client, &client.redirect_uri)
}

fn login_gemini_device(
    dir: &std::path::Path,
    device_auth_url: &str,
    token_url: &str,
) -> Result<DeviceCodePrompt, String> {
    let client = gemini_client(token_url, Some(device_auth_url));
    login_oauth_device(dir, "gemini", &client, |_| {}, Some(Duration::ZERO))
}

#[test]
fn exchange_saves_oauth_file_keeps_api_key() {
    let (url, requests) = scripted_server(vec![(
        200,
        r#"{"access_token":"ya29.test","refresh_token":"refresh-keep","expires_in":3600}"#.into(),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let mut existing = BTreeMap::new();
    existing.insert("gemini".into(), "api-key-keep".into());
    existing.insert("nim".into(), "keep-me".into());
    save(dir.path(), &existing).unwrap();
    login_gemini(dir.path(), "auth-code-xyz", &url).unwrap();
    let creds = load(dir.path()).unwrap();
    assert_eq!(
        creds.get("gemini").map(String::as_str),
        Some("api-key-keep")
    );
    assert_eq!(creds.get("nim").map(String::as_str), Some("keep-me"));
    let oauth: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join(oauth_file("gemini"))).unwrap(),
    )
    .unwrap();
    assert_eq!(oauth["access_token"], "ya29.test");
    assert_eq!(oauth["refresh_token"], "refresh-keep");
    assert!(oauth.get("expires_at").and_then(|v| v.as_u64()).is_some());
    let captured = requests.lock().unwrap();
    let body = String::from_utf8_lossy(&captured[0]);
    let form = body.split("\r\n\r\n").nth(1).unwrap();
    assert!(form.contains("auth-code-xyz"), "{form}");
    assert!(form.contains("verifier-test"), "{form}");
    assert!(!form.contains("ya29.test"), "{form}");
}

#[test]
fn exchange_failure_preserves_existing() {
    let dir = tempfile::tempdir().unwrap();
    let mut existing = BTreeMap::new();
    existing.insert("gemini".into(), "old-key".into());
    save(dir.path(), &existing).unwrap();
    let (url, _) = scripted_server(vec![(400, r#"{"error":"invalid_grant"}"#.into())]);
    let err = login_gemini(dir.path(), "bad-code", &url).unwrap_err();
    assert!(
        err.contains("400") || err.contains("invalid_grant"),
        "{err}"
    );
    let creds = load(dir.path()).unwrap();
    assert_eq!(creds.get("gemini").map(String::as_str), Some("old-key"));
    assert!(!dir.path().join(oauth_file("gemini")).exists());
}

#[test]
fn authorize_url_contains_client_challenge_method_and_redirect() {
    let pkce = devcode::auth::generate_pkce().unwrap();
    let client = OAuthClient::for_connector("gemini", &OAuthOverrides::default()).unwrap();
    let url = authorize_url_for(&client, &pkce, &client.redirect_uri);
    assert!(url.contains(devcode::auth::CLIENT_ID), "{url}");
    assert!(url.contains("code_challenge_method=S256"), "{url}");
    assert!(
        url.contains("redirect_uri=https%3A%2F%2Fcodeassist.google.com%2Fauthcode"),
        "{url}"
    );
    assert!(url.contains("cloud-platform"), "{url}");
    assert!(url.contains("userinfo.email"), "{url}");
    assert!(url.contains("userinfo.profile"), "{url}");
}

#[test]
fn oauth_rejects_non_gemini() {
    let root = tempfile::tempdir().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let dir = storage.path().join("config");
    let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", &dir)
        .env("DEVCODE_CREDENTIALS_STORE", "file")
        .args(["auth", "login", "nim", "--oauth", "--with-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"should-not-be-read\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("OAuth client_id required for 'nim'"), "{err}");
    assert!(!dir.join("credentials.json").exists());
    assert!(!dir.join(oauth_file("gemini")).exists());
}

#[test]
fn expired_oauth_refreshes_automatically_and_preserves_refresh_token() {
    let dir = tempfile::tempdir().unwrap();
    save_oauth(
        dir.path(),
        &StoredOAuth {
            access_token: "expired-access".into(),
            refresh_token: Some("keep-refresh".into()),
            expires_at: Some(1),
            project_id: Some("proj-123".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let (url, requests) = scripted_server(vec![(
        200,
        r#"{"access_token":"fresh-access","expires_in":3600}"#.into(),
    )]);
    let refreshed = valid_gemini_oauth(dir.path(), &url).unwrap().unwrap();
    assert_eq!(refreshed.access_token, "fresh-access");
    assert_eq!(refreshed.refresh_token.as_deref(), Some("keep-refresh"));
    assert_eq!(refreshed.project_id.as_deref(), Some("proj-123"));
    let captured = requests.lock().unwrap();
    let form = String::from_utf8_lossy(&captured[0]);
    assert!(form.contains("grant_type=refresh_token"), "{form}");
    assert!(form.contains("refresh_token=keep-refresh"), "{form}");
}

#[test]
fn loopback_server_receives_code_and_rejects_bad_state() {
    let server = LoopbackServer::bind().unwrap();
    let uri = server.redirect_uri.clone();
    let addr = uri
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let handle =
        thread::spawn(move || server.wait_for_code("expected-state", Duration::from_secs(5)));
    // A request line alone must not finish login before the headers arrive.
    let mut partial = TcpStream::connect(&addr).unwrap();
    partial
        .write_all(b"GET /oauth2callback?code=partial&state=expected-state HTTP/1.1\r\n")
        .unwrap();
    partial.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(partial.read(&mut [0]).unwrap(), 0);

    let mut stream = TcpStream::connect(&addr).unwrap();
    write!(
        stream,
        "GET /oauth2callback?code=cb-auth-code&state=expected-state HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    stream.flush().unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.contains("200 OK"), "{response}");
    assert_eq!(handle.join().unwrap().unwrap(), "cb-auth-code");

    let server2 = LoopbackServer::bind().unwrap();
    let addr2 = server2
        .redirect_uri
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let handle2 =
        thread::spawn(move || server2.wait_for_code("expected-state", Duration::from_secs(5)));
    let mut stream2 = TcpStream::connect(&addr2).unwrap();
    write!(
        stream2,
        "GET /oauth2callback?code=cb-auth-code&state=wrong-state HTTP/1.1\r\nHost: {addr2}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    stream2.flush().unwrap();
    let mut bad_resp = String::new();
    stream2.read_to_string(&mut bad_resp).unwrap();
    assert!(bad_resp.contains("400 Bad Request"), "{bad_resp}");

    let mut error_stream = TcpStream::connect(&addr2).unwrap();
    write!(
        error_stream,
        "GET /oauth2callback?error=access_denied HTTP/1.1\r\nHost: {addr2}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    error_stream.flush().unwrap();
    let mut error_resp = String::new();
    error_stream.read_to_string(&mut error_resp).unwrap();
    assert!(error_resp.contains("State mismatch"), "{error_resp}");

    // A stray bad-state callback must not abort the login; the real callback still succeeds.
    let mut stream3 = TcpStream::connect(&addr2).unwrap();
    write!(
        stream3,
        "GET /oauth2callback?code=real-after-bad&state=expected-state HTTP/1.1\r\nHost: {addr2}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    stream3.flush().unwrap();
    assert_eq!(handle2.join().unwrap().unwrap(), "real-after-bad");
}

#[test]
fn device_code_poll_handles_pending_slow_down_and_saves_oauth() {
    // Google returns verification_url and string numbers.
    let (device_url, _) = scripted_server(vec![(
        200,
        serde_json::json!({
            "device_code": "dev-code-123",
            "user_code": "WXYZ-1234",
            "verification_url": "https://www.google.com/device",
            "expires_in": "300",
            "interval": "1"
        })
        .to_string(),
    )]);
    let (token_url, token_reqs) = scripted_server(vec![
        (400, r#"{"error":"authorization_pending"}"#.into()),
        (428, r#"{"error":"slow_down"}"#.into()),
        (
            200,
            r#"{"access_token":"ya29.device","refresh_token":"ref-device","expires_in":3600}"#
                .into(),
        ),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let prompt = login_gemini_device(dir.path(), &device_url, &token_url).unwrap();
    assert_eq!(prompt.verification_uri, "https://www.google.com/device");
    assert_eq!(prompt.interval, 1);
    assert_eq!(token_reqs.lock().unwrap().len(), 3);
    let saved = valid_gemini_oauth(dir.path(), &token_url).unwrap().unwrap();
    assert_eq!(saved.access_token, "ya29.device");
    assert_eq!(saved.refresh_token.as_deref(), Some("ref-device"));
}

#[test]
fn device_code_denied_returns_error_without_writing() {
    let (device_url, _) = scripted_server(vec![(
        200,
        serde_json::json!({
            "device_code": "dev-code-deny",
            "user_code": "DENY-0001",
            "verification_uri": "https://example.invalid/device",
            "expires_in": 60,
            "interval": 1
        })
        .to_string(),
    )]);
    let (token_url, _) = scripted_server(vec![(400, r#"{"error":"access_denied"}"#.into())]);
    let dir = tempfile::tempdir().unwrap();
    let err = login_gemini_device(dir.path(), &device_url, &token_url).unwrap_err();
    assert!(err.contains("denied"), "{err}");
    assert!(!dir.path().join(oauth_file("gemini")).exists());
}

#[test]
fn non_gemini_oauth_saves_per_provider_slot_and_refreshes() {
    use devcode::auth::{
        delete_oauth_for, has_oauth_for, login_oauth_with_redirect, oauth_slot, stored_oauth_slots,
        valid_oauth_for, OAuthClient, OAuthOverrides,
    };

    let (token_url, _) = scripted_server(vec![
        (
            200,
            r#"{"access_token":"ant-oauth-1","refresh_token":"ant-ref-1","expires_in":10}"#.into(),
        ),
        (
            200,
            r#"{"access_token":"ant-oauth-2","refresh_token":"ant-ref-2","expires_in":3600}"#
                .into(),
        ),
    ]);
    let client = OAuthClient::for_connector(
        "anthropic",
        &OAuthOverrides {
            client_id: Some("ant-client".into()),
            token_url: Some(token_url),
            ..Default::default()
        },
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    login_oauth_with_redirect(
        dir.path(),
        "anthropic",
        "code-ant",
        &pkce(),
        &client,
        &client.redirect_uri,
    )
    .unwrap();
    assert!(stored_oauth_slots(dir.path()).contains(&oauth_slot("anthropic")));

    // expires_in=10 is inside the refresh window.
    let refreshed = valid_oauth_for(dir.path(), "anthropic").unwrap().unwrap();
    assert_eq!(refreshed.access_token, "ant-oauth-2");
    assert_eq!(refreshed.refresh_token.as_deref(), Some("ant-ref-2"));

    delete_oauth_for(dir.path(), "anthropic").unwrap();
    assert!(!has_oauth_for(dir.path(), "anthropic"));
}

#[test]
fn openai_device_flow_uses_deviceauth_json_and_exchanges_code() {
    use devcode::auth::{load_oauth_for, login_oauth_device, OAuthClient, OAuthOverrides};

    let (base, reqs) = scripted_server(vec![
        (
            200,
            serde_json::json!({
                "device_auth_id": "da-openai-1",
                "usercode": "OAI-9876",
                "interval": "1"
            })
            .to_string(),
        ),
        (403, r#"{"error":"authorization_pending"}"#.into()),
        (
            200,
            serde_json::json!({
                "authorization_code": "auth-code-oai",
                "code_verifier": "verifier-oai",
                "code_challenge": "challenge-oai"
            })
            .to_string(),
        ),
        (
            200,
            r#"{"access_token":"oai-dev-tok","refresh_token":"oai-dev-ref","expires_in":3600}"#
                .into(),
        ),
    ]);
    let client = OAuthClient::for_connector(
        "openai",
        &OAuthOverrides {
            client_id: Some("oai-client-id".into()),
            device_auth_url: Some(format!("{base}/api/accounts/deviceauth/usercode")),
            token_url: Some(format!("{base}/oauth/token")),
            ..Default::default()
        },
    )
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let prompt =
        login_oauth_device(dir.path(), "openai", &client, |_| {}, Some(Duration::ZERO)).unwrap();
    assert_eq!(prompt.verification_uri, format!("{base}/codex/device"));

    let saved = load_oauth_for(dir.path(), "openai").unwrap().unwrap();
    assert_eq!(saved.access_token, "oai-dev-tok");

    let captured = reqs.lock().unwrap();
    let poll = String::from_utf8_lossy(&captured[1]);
    assert!(poll.contains(r#""device_auth_id":"da-openai-1""#), "{poll}");
    let exchange = String::from_utf8_lossy(&captured[3]);
    assert!(exchange.starts_with("POST /oauth/token "), "{exchange}");
    assert!(
        exchange.contains("code_verifier=verifier-oai"),
        "{exchange}"
    );
}

#[test]
fn gemini_device_flow_accepts_verification_url_and_string_interval() {
    let (device_url, _) = scripted_server(vec![(
        200,
        r#"{"device_code":"d","user_code":"U","verification_url":"https://www.google.com/device","expires_in":"300","interval":"1"}"#.into(),
    )]);
    let (token_url, _) = scripted_server(vec![(
        200,
        r#"{"access_token":"ya29.goog-str","refresh_token":"r","expires_in":3600}"#.into(),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let prompt = login_gemini_device(dir.path(), &device_url, &token_url).unwrap();
    assert_eq!(prompt.verification_uri, "https://www.google.com/device");
    assert_eq!(prompt.interval, 1);
    assert_eq!(prompt.expires_in, 300);
}

#[test]
fn gemini_refresh_uses_the_client_that_issued_the_token() {
    let dir = tempfile::tempdir().unwrap();
    save_oauth(
        dir.path(),
        &StoredOAuth {
            access_token: "expired-access".into(),
            refresh_token: Some("own-refresh".into()),
            expires_at: Some(1),
            client_id: Some("own-client".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let (url, requests) = scripted_server(vec![(
        200,
        r#"{"access_token":"fresh-access","expires_in":3600}"#.into(),
    )]);
    valid_gemini_oauth(dir.path(), &url).unwrap().unwrap();
    let captured = requests.lock().unwrap();
    let form = String::from_utf8_lossy(&captured[0]);
    assert!(form.contains("client_id=own-client"), "{form}");
}

/// Reruns `test` of this file in a child process with OAuth client settings in its environment, so
/// that other tests do not see them. Returns true in the child.
fn in_child_with_client_env(test: &str) -> bool {
    if std::env::var_os("DEVCODE_OAUTH_CLIENT_SECRET").is_some() {
        return true;
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env("DEVCODE_OAUTH_CLIENT_ID", "env-client")
        .env("DEVCODE_OAUTH_CLIENT_SECRET", "env-secret")
        .status()
        .unwrap();
    assert!(status.success());
    false
}

/// The form that a refresh sends for a stored Gemini login of `client_id`.
fn refresh_form(dir: &std::path::Path, client_id: &str) -> String {
    let mut stored = devcode::auth::load_oauth_for(dir, "gemini")
        .unwrap()
        .unwrap_or_default();
    stored.client_id = Some(client_id.into());
    stored.refresh_token = Some("refresh".into());
    stored.expires_at = Some(1);
    save_oauth(dir, &stored).unwrap();
    let (url, requests) = scripted_server(vec![(200, r#"{"access_token":"fresh"}"#.into())]);
    valid_gemini_oauth(dir, &url).unwrap().unwrap();
    let captured = requests.lock().unwrap();
    String::from_utf8_lossy(&captured[0]).into_owned()
}

#[test]
fn refresh_never_mixes_the_builtin_client_with_another_secret() {
    use devcode::auth::{CLIENT_ID, CLIENT_SECRET};
    let dir = tempfile::tempdir().unwrap();
    // A custom client never gets the built-in secret.
    let form = refresh_form(dir.path(), "own-client");
    assert!(form.contains("client_id=own-client"), "{form}");
    assert!(!form.contains("client_secret"), "{form}");

    if !in_child_with_client_env("refresh_never_mixes_the_builtin_client_with_another_secret") {
        return;
    }
    // The built-in client ignores the environment at login and at refresh.
    let builtin = OAuthOverrides {
        client_id: Some(CLIENT_ID.into()),
        ..Default::default()
    };
    let client = OAuthClient::for_connector("gemini", &builtin).unwrap();
    assert_eq!(client.client_secret.as_deref(), Some(CLIENT_SECRET));
    let form = refresh_form(dir.path(), CLIENT_ID);
    assert!(
        form.contains(&format!("client_secret={CLIENT_SECRET}")),
        "{form}"
    );
    // The environment secret goes only to the client that the environment names.
    let form = refresh_form(dir.path(), "env-client");
    assert!(form.contains("client_secret=env-secret"), "{form}");
}

#[test]
fn custom_client_refreshes_with_the_secret_used_at_login() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _) = scripted_server(vec![(
        200,
        r#"{"access_token":"first","refresh_token":"refresh","expires_in":3600}"#.into(),
    )]);
    let overrides = OAuthOverrides {
        client_id: Some("own-client".into()),
        client_secret: Some("own-secret".into()),
        token_url: Some(url),
        ..Default::default()
    };
    let client = OAuthClient::for_connector("gemini", &overrides).unwrap();
    login_oauth_with_redirect(
        dir.path(),
        "gemini",
        "code",
        &pkce(),
        &client,
        &client.redirect_uri,
    )
    .unwrap();
    for _ in 0..2 {
        // The second refresh proves that a refresh keeps the stored secret.
        let form = refresh_form(dir.path(), "own-client");
        assert!(form.contains("client_secret=own-secret"), "{form}");
    }
}
