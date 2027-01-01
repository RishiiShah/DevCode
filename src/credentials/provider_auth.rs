use super::store::{
    connector_of, load, read_active_slot, selected_slot_name, stored_key, switched_key,
};
use super::{config_dir, ensure_outside_workspace};
use std::io;
use std::path::PathBuf;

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
}
