pub use crate::profile::Profile;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Jsonl,
}

fn parse_provider_preset(name: &str) -> Result<String, String> {
    if crate::config::preset(name).is_some() {
        Ok(name.to_owned())
    } else {
        Err(format!(
            "unknown provider '{name}'; choose one of: {}",
            crate::config::PRESETS.map(|p| p.name).join(", ")
        ))
    }
}

#[derive(Parser, Debug, Clone, PartialEq, Eq)]
#[command(
    name = "devcode",
    version,
    about = "DevCode agentic harness",
    long_about = None
)]
pub struct Cli {
    /// Start in this project directory
    #[arg(short = 'C', long = "cd", value_name = "DIR")]
    pub directory: Option<std::path::PathBuf>,

    #[arg(long, value_enum, default_value_t = Profile::Build)]
    pub profile: Profile,

    /// Startup provider preset (`nim`, `gemini`). Fills connector, base URL, and key env.
    #[arg(long, value_parser = parse_provider_preset)]
    pub provider: Option<String>,

    /// Automatically approve proposed file edits
    #[arg(short = 'y', long = "yes", default_value_t = false)]
    pub yes: bool,

    /// Finish without fresh tests: records the bypass in the audit log and reports unverified
    #[arg(long, default_value_t = false)]
    pub skip_tests: bool,

    /// Append metadata-only agent step traces
    #[arg(long, default_value_t = false)]
    pub trace: bool,

    /// Use the plain line-based REPL instead of the full-screen interface
    #[arg(long, default_value_t = false)]
    pub plain: bool,

    /// Draw the TUI inline, preserving terminal scrollback
    #[arg(long, conflicts_with = "plain")]
    pub no_alt_screen: bool,

    /// Emit versioned JSON Lines progress and final status for a direct prompt
    #[arg(long, value_enum, requires = "prompt")]
    pub output: Option<OutputFormat>,

    /// Continue the most recent conversation in this folder
    #[arg(short = 'c', long = "continue", conflicts_with = "resume")]
    pub continue_last: bool,

    /// Resume a saved conversation by ID; without an ID, pick one from a list
    #[arg(long, value_name = "ID", num_args = 0..=1, default_missing_value = "")]
    pub resume: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,

    /// Run one prompt and exit. Use - to read a multiline prompt from stdin (1 MiB max)
    #[arg(value_name = "PROMPT")]
    pub prompt: Option<String>,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Extract a retained pre-command snapshot without modifying project files
    Recover { session: String, step: usize },
    /// Manage stored provider credentials
    Auth {
        #[command(subcommand)]
        action: AuthCommand,
    },
    /// Roll back the entire latest session (or step N and later)
    Rollback {
        /// Restore the state before this step
        #[arg(long)]
        step: Option<usize>,
    },
    /// Remove expired checkpoints and unreferenced blobs (NFR-7)
    Gc {
        /// Preview expired artifacts without deleting state
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum AuthCommand {
    /// Store a connector credential. Do not paste the key with the command; wait for the hidden prompt.
    Login {
        name: Option<String>,
        #[arg(long)]
        with_stdin: bool,
        /// OAuth 2.0 PKCE login (`gemini`, or custom via `--client-id` / `DEVCODE_OAUTH_CLIENT_ID`).
        #[arg(long)]
        oauth: bool,
        /// Use RFC 8628 OAuth 2.0 device authorization grant (`--device`).
        #[arg(long)]
        device: bool,
        /// OAuth client id override (also `DEVCODE_OAUTH_CLIENT_ID`).
        #[arg(long)]
        client_id: Option<String>,
        /// OAuth authorization endpoint override (also `DEVCODE_OAUTH_AUTHORIZE_URL`).
        #[arg(long)]
        auth_url: Option<String>,
        /// OAuth token endpoint override (also `DEVCODE_OAUTH_TOKEN_URL`).
        #[arg(long)]
        token_url: Option<String>,
        /// RFC 8628 device authorization endpoint override (also `DEVCODE_OAUTH_DEVICE_URL`).
        #[arg(long)]
        device_url: Option<String>,
    },
    /// Select a stored credential. Does not change the provider.
    Switch { name: String },
    /// List stored connector names
    List,
    /// Remove a connector credential
    Logout { name: String },
}

impl Cli {
    pub fn apply_provider_preset(&self, config: &mut crate::config::Config) {
        if let Some(name) = self.provider.as_deref() {
            match &mut config.provider {
                Some(provider) => provider.apply_named_preset(name),
                None => config.provider = crate::config::provider_from_preset(name),
            }
        }
        if let Some(provider) = &mut config.provider {
            provider.infer_connector();
        }
    }
}
