use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const CLIENT_ID: &str =
    "681255809395-oo8ft2oprdrnp9e3aqf6av3hmdib135j.apps.googleusercontent.com";
pub const CLIENT_SECRET: &str = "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";
pub const REDIRECT_URI: &str = "https://codeassist.google.com/authcode";
pub const AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const DEFAULT_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const DEFAULT_DEVICE_AUTH_URL: &str = "https://oauth2.googleapis.com/device/code";
pub const OAUTH_SLOT: &str = "gemini:oauth";

const SCOPES: &[&str] = &[
    "https://www.googleapis.com/auth/cloud-platform",
    "https://www.googleapis.com/auth/userinfo.email",
    "https://www.googleapis.com/auth/userinfo.profile",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OAuthOverrides {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub authorize_url: Option<String>,
    pub token_url: Option<String>,
    pub device_auth_url: Option<String>,
    pub scopes: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    pub authorize_url: String,
    pub token_url: String,
    pub device_auth_url: Option<String>,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
}

pub fn validate_connector(connector: &str) -> Result<(), String> {
    if connector.is_empty()
        || connector.contains(['/', '\\', '.', ':'])
        || !connector
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid oauth connector '{connector}'"));
    }
    Ok(())
}

pub fn oauth_file(connector: &str) -> String {
    format!("oauth-{connector}.json")
}

pub fn oauth_keyring_account(connector: &str) -> String {
    format!("oauth-{connector}")
}

pub fn oauth_slot(connector: &str) -> String {
    format!("{connector}:oauth")
}

impl OAuthClient {
    /// Non-Gemini providers require `client_id` via flag or `DEVCODE_OAUTH_CLIENT_ID`.
    pub fn for_connector(connector: &str, overrides: &OAuthOverrides) -> Result<Self, String> {
        validate_connector(connector)?;
        let env_opt = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        struct OAuthPreset {
            auth: Option<&'static str>,
            token: Option<&'static str>,
            device: Option<&'static str>,
            id: Option<&'static str>,
            secret: Option<&'static str>,
            redirect: &'static str,
            scopes: &'static [&'static str],
        }
        let preset = match connector {
            "gemini" => OAuthPreset {
                auth: Some(AUTHORIZE_URL),
                token: Some(DEFAULT_TOKEN_URL),
                device: Some(DEFAULT_DEVICE_AUTH_URL),
                id: Some(CLIENT_ID),
                secret: Some(CLIENT_SECRET),
                redirect: REDIRECT_URI,
                scopes: SCOPES,
            },
            "anthropic" => OAuthPreset {
                auth: Some("https://claude.ai/oauth/authorize"),
                token: Some("https://console.anthropic.com/v1/oauth/token"),
                device: None,
                id: None,
                secret: None,
                redirect: "https://console.anthropic.com/oauth/code/callback",
                scopes: &["org:create_api_key", "user:profile", "user:inference"],
            },
            "openai" => OAuthPreset {
                auth: Some("https://auth.openai.com/oauth/authorize"),
                token: Some("https://auth.openai.com/oauth/token"),
                device: Some("https://auth.openai.com/api/accounts/deviceauth/usercode"),
                id: None,
                secret: None,
                redirect: "http://127.0.0.1:1455/auth/callback",
                scopes: &["openid", "profile", "email", "offline_access"],
            },
            _ => OAuthPreset {
                auth: None,
                token: None,
                device: None,
                id: None,
                secret: None,
                redirect: REDIRECT_URI,
                scopes: &[],
            },
        };

        let client_id = overrides
            .client_id
            .clone()
            .or_else(|| env_opt("DEVCODE_OAUTH_CLIENT_ID"))
            .or_else(|| preset.id.map(str::to_owned))
            .ok_or_else(|| {
                format!(
                    "OAuth client_id required for '{connector}'; pass --client-id ID or set DEVCODE_OAUTH_CLIENT_ID"
                )
            })?;
        let authorize_url = overrides
            .authorize_url
            .clone()
            .or_else(|| env_opt("DEVCODE_OAUTH_AUTHORIZE_URL"))
            .or_else(|| preset.auth.map(str::to_owned))
            .ok_or_else(|| {
                format!(
                    "OAuth authorize_url required for '{connector}'; pass --auth-url URL or set DEVCODE_OAUTH_AUTHORIZE_URL"
                )
            })?;
        let token_url = overrides
            .token_url
            .clone()
            .or_else(|| env_opt("DEVCODE_OAUTH_TOKEN_URL"))
            .or_else(|| preset.token.map(str::to_owned))
            .ok_or_else(|| {
                format!(
                    "OAuth token_url required for '{connector}'; pass --token-url URL or set DEVCODE_OAUTH_TOKEN_URL"
                )
            })?;
        let device_auth_url = overrides
            .device_auth_url
            .clone()
            .or_else(|| env_opt("DEVCODE_OAUTH_DEVICE_URL"))
            .or_else(|| preset.device.map(str::to_owned));
        // An id and its secret are one pair: a built-in client uses only its built-in secret, and
        // a custom client never gets that one.
        let client_secret = if preset.id == Some(client_id.as_str()) {
            preset.secret.map(str::to_owned)
        } else {
            overrides
                .client_secret
                .clone()
                .or_else(|| env_opt("DEVCODE_OAUTH_CLIENT_SECRET"))
        };
        let scopes = overrides
            .scopes
            .clone()
            .unwrap_or_else(|| preset.scopes.iter().map(|s| (*s).to_owned()).collect());

        Ok(Self {
            authorize_url,
            token_url,
            device_auth_url,
            client_id,
            client_secret,
            redirect_uri: preset.redirect.to_owned(),
            scopes,
        })
    }
}

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOAuth {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Secret of a custom client, kept for the refresh. Never set for a built-in client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
}

fn random_bytes(n: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; n];
    #[cfg(unix)]
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
    #[cfg(windows)]
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(bytes)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

fn urlencode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0xf) as usize] as char);
            }
        }
    }
    out
}

pub fn generate_pkce() -> io::Result<Pkce> {
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(32)?);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    let state = hex_encode(&random_bytes(32)?);
    Ok(Pkce {
        verifier,
        challenge,
        state,
    })
}

pub fn authorize_url_for(client: &OAuthClient, pkce: &Pkce, redirect_uri: &str) -> String {
    let scope = client.scopes.join(" ");
    let mut fields = vec![
        ("response_type", "code"),
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", redirect_uri),
        ("code_challenge", pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("state", pkce.state.as_str()),
    ];
    if !scope.is_empty() {
        fields.push(("scope", scope.as_str()));
    }
    let mut query = String::new();
    for (key, value) in fields {
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(key);
        query.push('=');
        query.push_str(&urlencode(value));
    }
    format!("{}?{query}", client.authorize_url)
}

/// Limits the whole request, so that a silent login server cannot hang DevCode.
const REQUEST_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

fn http_client(limit: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(limit).build()
}

/// Waits for the next poll of a device login. Returns the time limit of that request.
fn wait_to_poll(interval: Duration, deadline: Instant) -> Result<Duration, String> {
    std::thread::sleep(interval.min(deadline.saturating_duration_since(Instant::now())));
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("device authorization timed out".into());
    }
    Ok(remaining.min(REQUEST_LIMIT))
}

pub fn exchange_code_for_client(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    pkce: &Pkce,
    redirect_uri: &str,
) -> Result<GoogleTokens, String> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("code_verifier", pkce.verifier.as_str()),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    let response = http_client(REQUEST_LIMIT)
        .post(token_url)
        .set("Accept", "application/json")
        .send_form(&form);
    parse_token_response(response)
}

pub fn refresh_access_token_for_client(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
) -> Result<GoogleTokens, String> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    let response = http_client(REQUEST_LIMIT)
        .post(token_url)
        .set("Accept", "application/json")
        .send_form(&form);
    parse_token_response(response)
}

fn parse_u64_field(value: &serde_json::Value, key: &str) -> Option<u64> {
    value.get(key).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| v.as_str()?.trim().parse().ok())
    })
}

fn json_response(
    response: Result<ureq::Response, ureq::Error>,
    label: &str,
) -> Result<serde_json::Value, String> {
    match response {
        Ok(response) => response.into_json().map_err(|e| format!("{label}: {e}")),
        Err(ureq::Error::Status(code, response)) => Err(http_error(code, response)),
        Err(err) => Err(err.to_string()),
    }
}

/// Reads the first of `keys` that is present. An empty or non-text value counts as missing.
fn required_text(value: &serde_json::Value, keys: &[&str], label: &str) -> Result<String, String> {
    keys.iter()
        .find_map(|key| value.get(key))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{label} missing {}", keys[0]))
}

fn parse_token_response(
    response: Result<ureq::Response, ureq::Error>,
) -> Result<GoogleTokens, String> {
    let label = "token response";
    let value = json_response(response, label)?;
    let access_token = required_text(&value, &["access_token"], label)?;
    let refresh_token = value
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let expires_in = parse_u64_field(&value, "expires_in");
    Ok(GoogleTokens {
        access_token,
        refresh_token,
        expires_in,
    })
}

fn http_error(code: u16, response: ureq::Response) -> String {
    let body = response.into_string().unwrap_or_default();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return format!("HTTP {code}");
    };
    let error = value.get("error").and_then(|v| v.as_str()).unwrap_or("");
    let desc = value
        .get("error_description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    match (error.is_empty(), desc.is_empty()) {
        (false, false) => format!("HTTP {code}: {error} {desc}"),
        (false, true) => format!("HTTP {code}: {error}"),
        (true, false) => format!("HTTP {code}: {desc}"),
        (true, true) => format!("HTTP {code}"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn load_oauth_for(dir: &Path, connector: &str) -> io::Result<Option<StoredOAuth>> {
    validate_connector(connector).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let file = oauth_file(connector);
    let Some(raw) =
        crate::credentials::load_aux_secret(dir, &oauth_keyring_account(connector), &file)?
    else {
        return Ok(None);
    };
    let parsed = serde_json::from_str(&raw)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("invalid {file}")))?;
    Ok(Some(parsed))
}

pub fn delete_oauth_for(dir: &Path, connector: &str) -> io::Result<()> {
    validate_connector(connector).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    crate::credentials::delete_aux_secret(
        dir,
        &oauth_keyring_account(connector),
        &oauth_file(connector),
    )
}

pub fn has_oauth_for(dir: &Path, connector: &str) -> bool {
    validate_connector(connector).is_ok()
        && crate::credentials::has_aux_secret(
            dir,
            &oauth_keyring_account(connector),
            &oauth_file(connector),
        )
}

pub fn stored_oauth_slots(dir: &Path) -> Vec<String> {
    let mut found = std::collections::BTreeSet::new();
    for preset in &crate::config::PRESETS {
        if has_oauth_for(dir, preset.name) {
            found.insert(oauth_slot(preset.name));
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name();
            if let Some(stem) = name
                .to_str()
                .and_then(|n| n.strip_prefix("oauth-"))
                .and_then(|n| n.strip_suffix(".json"))
            {
                if has_oauth_for(dir, stem) {
                    found.insert(oauth_slot(stem));
                }
            }
        }
    }
    found.into_iter().collect()
}

pub fn save_oauth_for(dir: &Path, connector: &str, stored: &StoredOAuth) -> io::Result<()> {
    validate_connector(connector).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let payload = serde_json::to_string(stored).map_err(io::Error::other)?;
    crate::credentials::save_aux_secret(
        dir,
        &oauth_keyring_account(connector),
        &oauth_file(connector),
        &payload,
    )
}

pub fn load_oauth(dir: &Path) -> io::Result<Option<StoredOAuth>> {
    load_oauth_for(dir, "gemini")
}

pub fn save_oauth(dir: &Path, stored: &StoredOAuth) -> io::Result<()> {
    save_oauth_for(dir, "gemini", stored)
}

impl StoredOAuth {
    fn with_tokens(mut self, tokens: GoogleTokens) -> Self {
        self.access_token = tokens.access_token;
        self.refresh_token = tokens.refresh_token.or(self.refresh_token);
        self.expires_at = tokens
            .expires_in
            .map(|secs| now_secs().saturating_add(secs));
        self
    }
}

fn save_login(
    dir: &Path,
    connector: &str,
    client: &OAuthClient,
    tokens: GoogleTokens,
) -> Result<(), String> {
    let previous = load_oauth_for(dir, connector).ok().flatten();
    let same_client = previous.as_ref().is_some_and(|s| {
        s.client_id.as_deref() == Some(client.client_id.as_str())
            && s.token_url.as_deref() == Some(client.token_url.as_str())
    });
    let stored = StoredOAuth {
        refresh_token: if same_client {
            previous.as_ref().and_then(|s| s.refresh_token.clone())
        } else {
            None
        },
        project_id: if same_client {
            previous.and_then(|s| s.project_id)
        } else {
            None
        },
        client_id: Some(client.client_id.clone()),
        client_secret: client
            .client_secret
            .clone()
            .filter(|_| client.client_id != CLIENT_ID),
        token_url: Some(client.token_url.clone()),
        ..StoredOAuth::default()
    };
    save_oauth_for(dir, connector, &stored.with_tokens(tokens)).map_err(|e| e.to_string())
}

pub(crate) fn is_expired_soon(expires_at: Option<u64>) -> bool {
    expires_at.is_some_and(|exp| now_secs().saturating_add(60) >= exp)
}

pub fn valid_oauth_for(dir: &Path, connector: &str) -> Result<Option<StoredOAuth>, String> {
    let Some(stored) = load_oauth_for(dir, connector).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if !is_expired_soon(stored.expires_at) {
        return Ok(Some(stored));
    }
    force_refresh_oauth_for(dir, connector, &stored).map(Some)
}

/// Refreshes the stored OAuth grant for `connector` unconditionally using its `refresh_token`.
pub fn force_refresh_oauth_for(
    dir: &Path,
    connector: &str,
    stored: &StoredOAuth,
) -> Result<StoredOAuth, String> {
    refresh_oauth(dir, connector, stored, stored.token_url.as_deref())
}

fn refresh_oauth(
    dir: &Path,
    connector: &str,
    stored: &StoredOAuth,
    token_url: Option<&str>,
) -> Result<StoredOAuth, String> {
    let refresh = stored.refresh_token.as_deref().ok_or_else(|| {
        format!("{connector} OAuth token expired; run `devcode auth login {connector} --oauth`")
    })?;
    let defaults = OAuthClient::for_connector(
        connector,
        &OAuthOverrides {
            client_id: stored.client_id.clone(),
            token_url: token_url.map(str::to_owned),
            ..Default::default()
        },
    )
    .ok();
    let token_url = token_url
        .or_else(|| defaults.as_ref().map(|c| c.token_url.as_str()))
        .ok_or_else(|| {
            format!("{connector} OAuth token expired and has no token_url for refresh")
        })?;
    let client_id = stored
        .client_id
        .as_deref()
        .or_else(|| defaults.as_ref().map(|c| c.client_id.as_str()))
        .ok_or_else(|| {
            format!("{connector} OAuth token expired and has no client_id for refresh")
        })?;
    // The secret in the environment belongs to the client id in the environment, not to another
    // custom client that logged in earlier.
    let env_id = std::env::var("DEVCODE_OAUTH_CLIENT_ID").ok();
    let env_matches = client_id == CLIENT_ID || env_id.is_some_and(|id| id.trim() == client_id);
    let client_secret = stored.client_secret.as_deref().or_else(|| {
        let defaults = defaults.as_ref().filter(|_| env_matches)?;
        defaults.client_secret.as_deref()
    });
    let tokens = refresh_access_token_for_client(token_url, client_id, client_secret, refresh)
        .map_err(|e| match client_secret {
            Some(_) => e,
            None => format!(
                "{e}; no client secret is stored for this login. If the client needs one, run `devcode auth login {connector} --oauth` again"
            ),
        })?;
    let updated = stored.clone().with_tokens(tokens);
    save_oauth_for(dir, connector, &updated).map_err(|e| e.to_string())?;
    Ok(updated)
}

pub fn valid_gemini_oauth(dir: &Path, token_url: &str) -> Result<Option<StoredOAuth>, String> {
    let Some(stored) = load_oauth(dir).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if !is_expired_soon(stored.expires_at) {
        return Ok(Some(stored));
    }
    force_refresh_gemini_oauth(dir, token_url, &stored).map(Some)
}

/// Refreshes the stored Gemini OAuth grant unconditionally using its `refresh_token`.
pub fn force_refresh_gemini_oauth(
    dir: &Path,
    token_url: &str,
    stored: &StoredOAuth,
) -> Result<StoredOAuth, String> {
    refresh_oauth(dir, "gemini", stored, Some(token_url))
}

pub fn update_gemini_project_id(dir: &Path, project_id: &str) -> Result<(), String> {
    let Some(mut stored) = load_oauth(dir).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    stored.project_id = Some(project_id.to_owned());
    save_oauth(dir, &stored).map_err(|e| e.to_string())
}

/// Exchange an authorization code for any connector using `client` and save `oauth-<connector>.json`.
pub fn login_oauth_with_redirect(
    dir: &Path,
    connector: &str,
    code: &str,
    pkce: &Pkce,
    client: &OAuthClient,
    redirect_uri: &str,
) -> Result<(), String> {
    let tokens = exchange_code_for_client(
        &client.token_url,
        &client.client_id,
        client.client_secret.as_deref(),
        code,
        pkce,
        redirect_uri,
    )?;
    save_login(dir, connector, client, tokens)
}

fn is_openai_device_auth_url(url: &str) -> bool {
    url.trim_end_matches('/').ends_with("/deviceauth/usercode")
}

fn url_origin(url: &str) -> Result<String, String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("invalid URL '{url}'"))?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        return Err(format!("URL missing host: '{url}'"));
    }
    Ok(format!("{scheme}://{host}"))
}

fn request_openai_device_code(
    device_auth_url: &str,
    client_id: &str,
) -> Result<DeviceCodePrompt, String> {
    let origin = url_origin(device_auth_url)?;
    let response = http_client(REQUEST_LIMIT)
        .post(device_auth_url)
        .set("Accept", "application/json")
        .send_json(serde_json::json!({ "client_id": client_id }));
    let label = "device authorization response";
    let value = json_response(response, label)?;
    let device_code = required_text(&value, &["device_auth_id"], label)?;
    let user_code = required_text(&value, &["user_code", "usercode"], label)?;
    let interval = parse_u64_field(&value, "interval").unwrap_or(5).max(1);
    let expires_in = parse_u64_field(&value, "expires_in").unwrap_or(900);
    Ok(DeviceCodePrompt {
        device_code,
        user_code,
        verification_uri: format!("{origin}/codex/device"),
        verification_uri_complete: None,
        expires_in,
        interval,
    })
}

fn poll_openai_device_token(
    device_auth_url: &str,
    prompt: &DeviceCodePrompt,
    client: &OAuthClient,
    initial_interval: Duration,
    timeout: Duration,
) -> Result<GoogleTokens, String> {
    let origin = url_origin(device_auth_url)?;
    let prefix = device_auth_url
        .trim_end_matches('/')
        .strip_suffix("/usercode")
        .ok_or_else(|| format!("unexpected OpenAI device URL: {device_auth_url}"))?;
    let poll_url = format!("{prefix}/token");
    let redirect_uri = format!("{origin}/deviceauth/callback");
    let deadline = Instant::now() + timeout;
    loop {
        let limit = wait_to_poll(initial_interval, deadline)?;
        let response = http_client(limit)
            .post(&poll_url)
            .set("Accept", "application/json")
            .send_json(serde_json::json!({
                "device_auth_id": prompt.device_code,
                "user_code": prompt.user_code,
            }));
        match response {
            Ok(resp) => {
                let label = "device authorization token response";
                let value = json_response(Ok(resp), label)?;
                let authorization_code = required_text(&value, &["authorization_code"], label)?;
                let pkce = Pkce {
                    verifier: required_text(&value, &["code_verifier"], label)?,
                    // The token exchange sends only the verifier.
                    challenge: String::new(),
                    state: String::new(),
                };
                return exchange_code_for_client(
                    &client.token_url,
                    &client.client_id,
                    client.client_secret.as_deref(),
                    &authorization_code,
                    &pkce,
                    &redirect_uri,
                );
            }
            Err(ureq::Error::Status(403 | 404, _)) => continue,
            Err(ureq::Error::Status(code, resp)) => return Err(http_error(code, resp)),
            // The user can still approve the login, so poll again until the deadline.
            Err(err) if crate::agent::sse::timed_out(&err) => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
}

pub fn request_device_code(
    device_auth_url: &str,
    client_id: &str,
    scopes: &[&str],
) -> Result<DeviceCodePrompt, String> {
    let scope = scopes.join(" ");
    let mut form = vec![("client_id", client_id)];
    if !scope.is_empty() {
        form.push(("scope", scope.as_str()));
    }
    let response = http_client(REQUEST_LIMIT)
        .post(device_auth_url)
        .set("Accept", "application/json")
        .send_form(&form);
    let label = "device authorization response";
    let value = json_response(response, label)?;
    let device_code = required_text(&value, &["device_code"], label)?;
    let user_code = required_text(&value, &["user_code"], label)?;
    let verification_uri = required_text(&value, &["verification_uri", "verification_url"], label)?;
    let verification_uri_complete = value
        .get("verification_uri_complete")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let expires_in = parse_u64_field(&value, "expires_in").unwrap_or(600);
    let interval = parse_u64_field(&value, "interval").unwrap_or(5);
    Ok(DeviceCodePrompt {
        device_code,
        user_code,
        verification_uri,
        verification_uri_complete,
        expires_in,
        interval,
    })
}

pub fn poll_device_token(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    device_code: &str,
    initial_interval: Duration,
    timeout: Duration,
) -> Result<GoogleTokens, String> {
    let deadline = Instant::now() + timeout;
    let mut interval = initial_interval;
    loop {
        let limit = wait_to_poll(interval, deadline)?;
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code),
            ("client_id", client_id),
        ];
        if let Some(secret) = client_secret {
            form.push(("client_secret", secret));
        }
        match http_client(limit)
            .post(token_url)
            .set("Accept", "application/json")
            .send_form(&form)
        {
            Ok(resp) => return parse_token_response(Ok(resp)),
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                let parsed = serde_json::from_str::<serde_json::Value>(&body).ok();
                let err_code = parsed
                    .as_ref()
                    .and_then(|v| v.get("error"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match err_code {
                    "authorization_pending" => continue,
                    "slow_down" => {
                        interval = interval.saturating_add(Duration::from_secs(5));
                        continue;
                    }
                    "access_denied" => return Err("device authorization denied by user".into()),
                    "expired_token" => return Err("device authorization code expired".into()),
                    _ => {
                        let desc = parsed
                            .as_ref()
                            .and_then(|v| v.get("error_description"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if err_code.is_empty() {
                            return Err(format!("HTTP {code}"));
                        } else if desc.is_empty() {
                            return Err(format!("HTTP {code}: {err_code}"));
                        } else {
                            return Err(format!("HTTP {code}: {err_code} {desc}"));
                        }
                    }
                }
            }
            // The user can still approve the login, so poll again until the deadline.
            Err(err) if crate::agent::sse::timed_out(&err) => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
}

/// Runs RFC 8628 or OpenAI device authorization for `connector` and saves `oauth-<connector>.json`.
pub fn login_oauth_device(
    dir: &Path,
    connector: &str,
    client: &OAuthClient,
    notify_prompt: impl FnOnce(&DeviceCodePrompt),
    poll_interval_override: Option<Duration>,
) -> Result<DeviceCodePrompt, String> {
    let device_auth_url = client.device_auth_url.as_deref().ok_or_else(|| {
        format!("device authorization URL missing for '{connector}'; pass --device-url URL")
    })?;
    let openai_flow = is_openai_device_auth_url(device_auth_url);
    let prompt = if openai_flow {
        request_openai_device_code(device_auth_url, &client.client_id)?
    } else {
        let scopes: Vec<&str> = client.scopes.iter().map(String::as_str).collect();
        request_device_code(device_auth_url, &client.client_id, &scopes)?
    };
    notify_prompt(&prompt);
    let interval =
        poll_interval_override.unwrap_or_else(|| Duration::from_secs(prompt.interval.max(1)));
    let timeout = Duration::from_secs(prompt.expires_in.clamp(1, 900));
    let tokens = if openai_flow {
        poll_openai_device_token(device_auth_url, &prompt, client, interval, timeout)?
    } else {
        poll_device_token(
            &client.token_url,
            &client.client_id,
            client.client_secret.as_deref(),
            &prompt.device_code,
            interval,
            timeout,
        )?
    };
    save_login(dir, connector, client, tokens)?;
    Ok(prompt)
}

pub struct LoopbackServer {
    listener: TcpListener,
    pub redirect_uri: String,
}

impl LoopbackServer {
    pub fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            redirect_uri: format!("http://127.0.0.1:{port}/oauth2callback"),
        })
    }

    pub fn wait_for_code(self, expected_state: &str, timeout: Duration) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    if let Some(result) = handle_callback_connection(&mut stream, expected_state) {
                        return result;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err("OAuth callback timed out".into());
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => return Err(format!("OAuth callback listener error: {e}")),
            }
        }
    }
}

fn handle_callback_connection(
    stream: &mut std::net::TcpStream,
    expected_state: &str,
) -> Option<Result<String, String>> {
    let mut reader = BufReader::new(&*stream).take(32 * 1024);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    // Closing with unread headers can reset the socket and truncate the browser response.
    let mut header = Vec::new();
    loop {
        header.clear();
        if reader.read_until(b'\n', &mut header).ok()? == 0 {
            return None;
        }
        if header == b"\r\n" || header == b"\n" {
            break;
        }
    }
    let path = request_line.split_whitespace().nth(1).unwrap_or("/");
    if !path.starts_with("/oauth2callback") {
        let _ = write_http_html(
            stream,
            "404 Not Found",
            "<html><body>Not found</body></html>",
        );
        return None;
    }
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let params = parse_query(query);
    if params.get("state").map(String::as_str) != Some(expected_state) {
        let _ = write_http_html(
            stream,
            "400 Bad Request",
            "<html><body>State mismatch. You may close this tab.</body></html>",
        );
        return None;
    }
    if let Some(err) = params.get("error") {
        let desc = params
            .get("error_description")
            .map(String::as_str)
            .unwrap_or("");
        let _ = write_http_html(
            stream,
            "400 Bad Request",
            "<html><body>Authentication failed. You may close this tab.</body></html>",
        );
        return Some(Err(if desc.is_empty() {
            format!("Google OAuth error: {err}")
        } else {
            format!("Google OAuth error: {err} ({desc})")
        }));
    }
    let Some(code) = params.get("code").filter(|c| !c.is_empty()) else {
        let _ = write_http_html(
            stream,
            "400 Bad Request",
            "<html><body>Missing authorization code.</body></html>",
        );
        return Some(Err("missing authorization code in callback".into()));
    };
    let _ = write_http_html(
        stream,
        "200 OK",
        "<html><body>Authentication succeeded. You may close this tab and return to DevCode.</body></html>",
    );
    Some(Ok(code.clone()))
}

fn write_http_html(stream: &mut std::net::TcpStream, status: &str, body: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

fn parse_query(query: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(urldecode(k), urldecode(v));
    }
    map
}

fn urldecode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Program and leading arguments that open a URL. No shell reads the URL: `cmd /C start` would
/// split it at each `&`.
fn browser_opener(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["open"],
        "windows" => &["rundll32.exe", "url.dll,FileProtocolHandler"],
        _ => &["xdg-open"],
    }
}

pub fn open_browser(url: &str) {
    let opener = browser_opener(std::env::consts::OS);
    let _ = std::process::Command::new(opener[0])
        .args(&opener[1..])
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
#[test]
fn browser_opener_never_uses_a_shell() {
    assert_eq!(browser_opener("macos"), ["open"]);
    assert_eq!(browser_opener("linux"), ["xdg-open"]);
    assert_eq!(
        browser_opener("windows"),
        ["rundll32.exe", "url.dll,FileProtocolHandler"]
    );
}

#[cfg(test)]
mod relogin_refresh_tests {
    use super::*;

    #[test]
    fn relogin_without_refresh_token_preserves_existing_refresh_token() {
        let dir = tempfile::tempdir().unwrap();
        let client = OAuthClient {
            authorize_url: "https://example.test/auth".into(),
            token_url: "https://example.test/token".into(),
            device_auth_url: None,
            client_id: "cid".into(),
            client_secret: None,
            redirect_uri: "http://127.0.0.1/callback".into(),
            scopes: vec![],
        };
        save_login(
            dir.path(),
            "gemini",
            &client,
            GoogleTokens {
                access_token: "A1".into(),
                refresh_token: Some("R1".into()),
                expires_in: Some(3600),
            },
        )
        .unwrap();

        save_login(
            dir.path(),
            "gemini",
            &client,
            GoogleTokens {
                access_token: "A2".into(),
                refresh_token: None,
                expires_in: Some(3600),
            },
        )
        .unwrap();

        let stored = load_oauth_for(dir.path(), "gemini").unwrap().unwrap();
        assert_eq!(stored.access_token, "A2");
        assert_eq!(stored.refresh_token.as_deref(), Some("R1"));
    }
}

#[cfg(test)]
mod silent_server_tests {
    use super::*;

    #[test]
    fn every_login_request_gives_up_on_a_silent_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // The listener accepts connections in its backlog and never answers.
        let url = format!("http://{}/usercode", listener.local_addr().unwrap());
        let (done, results) = std::sync::mpsc::channel();
        for call in 0..6 {
            let (done, url) = (done.clone(), url.clone());
            std::thread::spawn(move || {
                let pkce = Pkce {
                    verifier: "v".into(),
                    challenge: String::new(),
                    state: String::new(),
                };
                let second = Duration::from_secs(1);
                let failed = match call {
                    0 => exchange_code_for_client(&url, "id", None, "code", &pkce, "r").is_err(),
                    1 => refresh_access_token_for_client(&url, "id", None, "refresh").is_err(),
                    2 => request_openai_device_code(&url, "id").is_err(),
                    3 => {
                        let client = OAuthClient {
                            authorize_url: String::new(),
                            token_url: url.clone(),
                            device_auth_url: Some(url.clone()),
                            client_id: "id".into(),
                            client_secret: None,
                            redirect_uri: String::new(),
                            scopes: vec![],
                        };
                        let prompt = DeviceCodePrompt {
                            device_code: "d".into(),
                            user_code: "u".into(),
                            verification_uri: String::new(),
                            verification_uri_complete: None,
                            expires_in: 1,
                            interval: 0,
                        };
                        poll_openai_device_token(&url, &prompt, &client, Duration::ZERO, second)
                            .is_err()
                    }
                    4 => request_device_code(&url, "id", &[]).is_err(),
                    _ => poll_device_token(&url, "id", None, "d", Duration::ZERO, second).is_err(),
                };
                let _ = done.send((call, failed));
            });
        }
        for _ in 0..6 {
            let (call, failed) = results
                .recv_timeout(Duration::from_secs(20))
                .expect("a login request is still waiting");
            assert!(failed, "call {call}");
        }
    }
}

#[cfg(test)]
mod slow_poll_tests {
    use super::*;

    /// Leaves the first request without an answer, then sends `bodies` in order.
    fn slow_server(bodies: Vec<&'static str>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/usercode", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let _silent = listener.accept().unwrap();
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    let line = line.to_ascii_lowercase();
                    if let Some(value) = line.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        url
    }

    #[test]
    fn a_device_login_survives_one_unanswered_poll() {
        let token = r#"{"access_token":"T"}"#;
        let limit = Duration::from_secs(30);
        let url = slow_server(vec![token]);
        let tokens = poll_device_token(&url, "id", None, "d", Duration::ZERO, limit).unwrap();
        assert_eq!(tokens.access_token, "T");

        let url = slow_server(vec![
            r#"{"authorization_code":"c","code_verifier":"v"}"#,
            token,
        ]);
        let client = OAuthClient {
            authorize_url: String::new(),
            token_url: url.clone(),
            device_auth_url: Some(url.clone()),
            client_id: "id".into(),
            client_secret: None,
            redirect_uri: String::new(),
            scopes: vec![],
        };
        let prompt = DeviceCodePrompt {
            device_code: "d".into(),
            user_code: "u".into(),
            verification_uri: String::new(),
            verification_uri_complete: None,
            expires_in: 30,
            interval: 0,
        };
        let tokens =
            poll_openai_device_token(&url, &prompt, &client, Duration::ZERO, limit).unwrap();
        assert_eq!(tokens.access_token, "T");
    }

    #[test]
    fn a_device_login_ends_at_its_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/usercode", listener.local_addr().unwrap());
        let limit = Duration::from_millis(100);
        let error = poll_device_token(&url, "id", None, "d", Duration::ZERO, limit).unwrap_err();
        assert_eq!(error, "device authorization timed out");
    }
}
