use super::Session;
use crate::agent::factory::{configured_model, UnavailableModel};
use crate::{agent, config, credentials, model_catalog, resolve_config, Cli, DevCodeError};

fn chat_model_ids(entries: Vec<model_catalog::ModelEntry>) -> Vec<String> {
    model_catalog::chat_models(entries)
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

impl Session {
    /// Re-reads `.devcode.json` and rebuilds the model; keeps tools and approval state.
    pub fn reload(&mut self, cli: &Cli) -> Result<(), DevCodeError> {
        let mut config =
            resolve_config(&self.root, cli).map_err(|e| DevCodeError::Config(e.to_string()))?;
        let agent_edited_config =
            agent::session::session_state(&self.tools)
                .ok()
                .is_some_and(|st| {
                    st.changes
                        .iter()
                        .any(|(p, _, _)| p == std::path::Path::new(".devcode.json"))
                });
        if agent_edited_config {
            config.verification = self.trusted_verification.clone();
        } else {
            self.trusted_verification = config.verification.clone();
        }
        // A running session must not lose isolation after a project config edit.
        config.sandbox = self.config.sandbox.clone();
        self.config = config;
        self.model.take();
        Ok(())
    }
    pub(super) fn model(&self) -> &dyn agent::Model {
        match self.model.get_or_init(|| {
            configured_model(&self.config).map_err(|e| UnavailableModel(e.to_string()))
        }) {
            Ok(model) => model.as_ref(),
            Err(error) => error,
        }
    }

    /// Inspect only an attempted connection. Opening the TUI must not unlock Keychain.
    pub fn startup_note(&self) -> Option<String> {
        self.model.get()?.as_ref().err().map(|e| e.0.clone())
    }

    pub(crate) fn cached_models(&self) -> Vec<String> {
        let Some(provider) = &self.config.provider else {
            return Vec::new();
        };
        credentials::config_dir()
            .ok()
            .and_then(|dir| model_catalog::load(&dir, provider))
            .map(|cache| chat_model_ids(cache.entries))
            .unwrap_or_default()
    }
    pub fn context_window(&self) -> Option<u64> {
        self.resolved_model().map(|m| m.context_window)
    }

    /// Where that window came from (`config`, `provider catalog`, `built-in catalog`,
    /// `default fallback`), for `/status`.
    pub fn context_window_source(&self) -> Option<&'static str> {
        self.resolved_model().map(|m| m.window_source.as_str())
    }

    pub(super) fn resolved_model(&self) -> Option<model_catalog::ResolvedModel> {
        let provider = self.config.provider.as_ref()?;
        Some(model_catalog::resolve_cached(provider))
    }

    pub fn provider_label(&self) -> String {
        match &self.config.provider {
            Some(p) => {
                let mut label = format!(
                    "{} · {}",
                    p.connector.as_deref().unwrap_or("custom"),
                    p.model
                );
                if let Some(effort) = p
                    .extra_body
                    .get("reasoning_effort")
                    .and_then(|v| v.as_str())
                {
                    label.push_str(&format!(" · effort {effort}"));
                }
                label
            }
            None => "no provider".into(),
        }
    }
    /// Rebuilds the model for `provider` and stores it. A missing key does not block the switch;
    /// the warning comes back so the UI can say how to fix it.
    fn apply_provider(&mut self, provider: config::ProviderConfig) -> Option<String> {
        self.config.provider = Some(provider);
        self.model.take();
        self.model();
        self.startup_note()
    }
    /// Effort values the current model accepts (empty: none selectable).
    pub fn effort_levels(&self) -> Vec<String> {
        self.config
            .provider
            .as_ref()
            .map(|p| p.effort_levels().into_iter().map(String::from).collect())
            .unwrap_or_default()
    }
    pub fn list_models(&self) -> Result<Vec<String>, DevCodeError> {
        match credentials::config_dir() {
            Ok(dir) => self.list_models_in(&dir),
            Err(_) => {
                let entries = self
                    .model()
                    .list_model_entries()
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                Ok(chat_model_ids(entries))
            }
        }
    }

    /// Lists chat/coding models using cache persistence in `dir` and falling back to cached
    /// catalog entries when the provider endpoint fails during an outage.
    pub fn list_models_in(&self, dir: &std::path::Path) -> Result<Vec<String>, DevCodeError> {
        match self.model().list_model_entries() {
            Ok(entries) => {
                if let Some(provider) = &self.config.provider {
                    let _ = model_catalog::save(dir, provider, entries.clone());
                }
                Ok(chat_model_ids(entries))
            }
            Err(err) => {
                if let Some(provider) = &self.config.provider {
                    if let Some(cached) = model_catalog::load_stale_fallback(dir, provider) {
                        let ids = chat_model_ids(cached.entries);
                        if !ids.is_empty() {
                            return Ok(ids);
                        }
                    }
                }
                Err(DevCodeError::Config(err.to_string()))
            }
        }
    }
    /// Switches the model id. Session only; `.devcode.json` is not rewritten.
    pub fn set_model(&mut self, id: &str) -> Result<Option<String>, DevCodeError> {
        let id = id.trim();
        let mut provider = self.config.provider.clone().ok_or_else(|| {
            DevCodeError::Config("no provider configured; run /provider first".into())
        })?;
        if id.is_empty() {
            return Err(DevCodeError::Config("model id cannot be empty".into()));
        }
        provider.model = id.to_owned();
        // An effort the new model does not accept would make every request fail.
        let still_valid = provider
            .extra_body
            .get("reasoning_effort")
            .and_then(|v| v.as_str())
            .is_none_or(|e| provider.effort_levels().contains(&e));
        if !still_valid {
            provider.extra_body.remove("reasoning_effort");
        }
        Ok(self.apply_provider(provider))
    }
    /// Switches to a preset provider with its default model. Session only.
    pub fn set_provider(&mut self, name: &str) -> Result<Option<String>, DevCodeError> {
        let preset = config::preset(name).ok_or_else(|| {
            DevCodeError::Config(format!(
                "unknown provider '{name}'; choose one of: {}",
                config::PRESETS.map(|p| p.name).join(", ")
            ))
        })?;
        let old = self.config.provider.clone();
        let provider = config::ProviderConfig {
            kind: preset.kind,
            base_url: preset.base_url.into(),
            api_key_env: preset.api_key_env.into(),
            connector: Some(preset.name.into()),
            model: preset.default_model.into(),
            context_window: old.as_ref().map_or(0, |p| p.context_window),
            max_rpm: old.and_then(|p| p.max_rpm),
            // Provider-specific options such as reasoning_effort do not carry over.
            extra_body: Default::default(),
            pricing: None,
            capabilities: None,
        };
        let warning = self.apply_provider(provider.clone());
        if let Ok(dir) = credentials::config_dir() {
            if let Err(e) = crate::settings::persist_provider(&dir, &provider) {
                let msg = format!("could not save default provider: {e}");
                return Ok(Some(match warning {
                    Some(w) => format!("{w}; {msg}"),
                    None => msg,
                }));
            }
        }
        Ok(warning)
    }
    /// Sets or clears reasoning effort (low, medium, high). Session only.
    pub fn set_effort(&mut self, level: Option<&str>) -> Result<Option<String>, DevCodeError> {
        let mut provider = self.config.provider.clone().ok_or_else(|| {
            DevCodeError::Config("no provider configured; run /provider first".into())
        })?;
        if !provider.supports_effort() {
            return Err(DevCodeError::Config(
                "reasoning effort is not supported for this provider".into(),
            ));
        }
        match level {
            None => {
                provider.extra_body.remove("reasoning_effort");
            }
            Some(l) if provider.effort_levels().contains(&l) => {
                provider
                    .extra_body
                    .insert("reasoning_effort".into(), serde_json::json!(l));
            }
            Some(other) => {
                let levels = provider.effort_levels();
                return Err(DevCodeError::Config(if levels.is_empty() {
                    format!("{} has no selectable reasoning effort", provider.model)
                } else {
                    format!(
                        "{} does not take effort '{other}'; choose default or {}",
                        provider.model,
                        levels.join(", ")
                    )
                }));
            }
        }
        Ok(self.apply_provider(provider))
    }
}
