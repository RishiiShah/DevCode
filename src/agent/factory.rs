use crate::{agent, auth, config, credentials, Config, DevCodeError};

pub(crate) fn configured_model(config: &Config) -> Result<Box<dyn agent::Model>, DevCodeError> {
    config
        .provider
        .clone()
        .ok_or_else(|| DevCodeError::Config("provider.model is missing from configuration".into()))
        .and_then(build_model)
}

pub(crate) struct UnavailableModel(pub(crate) String);

impl agent::Model for UnavailableModel {
    fn list_models(&self) -> Result<Vec<String>, agent::ModelError> {
        Err(agent::ModelError::Other(self.0.clone()))
    }
    fn complete(&self, _: &agent::Request) -> Result<agent::Response, agent::ModelError> {
        Err(agent::ModelError::Other(self.0.clone()))
    }
}

pub(crate) fn build_model(
    provider: config::ProviderConfig,
) -> Result<Box<dyn agent::Model>, DevCodeError> {
    if provider.model.trim().is_empty() {
        return Err(DevCodeError::Config(
            "provider.model is missing from configuration".into(),
        ));
    }
    let is_gemini = provider.connector.as_deref() == Some("gemini")
        || provider
            .base_url
            .contains("generativelanguage.googleapis.com")
        || provider.base_url.contains("cloudcode-pa.googleapis.com");
    Ok(match provider.kind {
        config::ProviderKind::OpenaiCompat if is_gemini => {
            let oauth_selected = credentials::config_dir()
                .ok()
                .and_then(|dir| crate::settings::load_user_settings(&dir).ok())
                .and_then(|s| s.active_slot)
                .is_some_and(|slot| slot == auth::OAUTH_SLOT);
            if oauth_selected {
                Box::new(
                    agent::code_assist::CodeAssist::new(provider)
                        .map_err(|e| DevCodeError::Config(e.to_string()))?,
                )
            } else {
                match agent::openai_compat::OpenAiCompat::new(provider.clone()) {
                    Ok(m) => Box::new(m),
                    Err(compat_err) => {
                        let has_oauth = credentials::config_dir()
                            .ok()
                            .is_some_and(|dir| auth::has_oauth_for(&dir, "gemini"));
                        if has_oauth {
                            Box::new(
                                agent::code_assist::CodeAssist::new(provider)
                                    .map_err(|e| DevCodeError::Config(e.to_string()))?,
                            )
                        } else {
                            return Err(DevCodeError::Config(compat_err.to_string()));
                        }
                    }
                }
            }
        }
        config::ProviderKind::OpenaiCompat => Box::new(
            agent::openai_compat::OpenAiCompat::new(provider)
                .map_err(|e| DevCodeError::Config(e.to_string()))?,
        ),
        config::ProviderKind::Anthropic => Box::new(
            agent::anthropic::Anthropic::new(provider)
                .map_err(|e| DevCodeError::Config(e.to_string()))?,
        ),
    })
}
