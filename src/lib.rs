pub mod agent;
pub mod approval;
pub mod auth;
mod auth_cli;
pub mod cli;
pub mod config;
pub mod conversation;
pub mod credentials;
pub mod discipline;
pub mod gate;
pub mod guard;
pub mod manifest;
pub mod model_catalog;
pub(crate) mod platform;
pub mod profile;
mod session;
mod settings;
pub mod state;
pub mod tools;
pub mod tui;

pub(crate) use agent::factory::build_model;
pub use cli::{Cli, Command};
pub use config::{
    default_test_globs, load_config, parse_config, provider_from_preset, resolve_config,
    resolve_config_at, Config, ConfigError, SandboxConfig, VerificationConfig,
};
pub use profile::{handle_slash_command, Profile};
pub use session::{
    open_session, run, run_with_runtime, stream_enabled, CompactionReport, RewindMode,
    RewindOutcome, RewindPoint, RunOutput, Session,
};
pub use settings::{load_user_settings, save_user_settings, UserSettings};

#[derive(Debug, PartialEq, Eq)]
pub enum DevCodeError {
    Config(String),
    NoManifest,
}
impl std::fmt::Display for DevCodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "{}", msg),
            Self::NoManifest => write!(f, "no manifest found"),
        }
    }
}
impl std::error::Error for DevCodeError {}
