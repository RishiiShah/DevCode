use crate::{auth, cli, credentials, guard, resolve_config, Cli, DevCodeError};

pub(crate) fn auth(
    root: &std::path::Path,
    cli: &Cli,
    action: &cli::AuthCommand,
) -> Result<Vec<String>, DevCodeError> {
    use std::io::{BufRead, IsTerminal};
    let dir = credentials::config_dir().map_err(|e| DevCodeError::Config(e.to_string()))?;
    let absolute = if dir.is_absolute() {
        dir
    } else {
        root.join(dir)
    };
    let mut ancestor = absolute.as_path();
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .ok_or_else(|| DevCodeError::Config("invalid credentials directory".into()))?;
    }
    let canonical = ancestor
        .canonicalize()
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
    let workspace = root
        .canonicalize()
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
    if canonical.starts_with(&workspace) {
        return Err(DevCodeError::Config(
            "credentials directory must be outside the workspace".into(),
        ));
    }
    match action {
        cli::AuthCommand::List => {
            let entries =
                credentials::load(&absolute).map_err(|e| DevCodeError::Config(e.to_string()))?;
            let settings = crate::settings::load_user_settings(&absolute)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            let configured = resolve_config(root, cli)
                .ok()
                .and_then(|c| c.provider)
                .and_then(|p| p.connector);
            let active = settings.active_slot.as_deref().or(configured.as_deref());
            let oauth_slots = auth::stored_oauth_slots(&absolute);
            Ok(credentials::account_lines_with_oauth_slots(
                &entries,
                active,
                &oauth_slots,
            ))
        }
        cli::AuthCommand::Switch { name } => {
            let ok = if credentials::is_oauth_slot(name) {
                name.strip_suffix(":oauth")
                    .is_some_and(|c| auth::has_oauth_for(&absolute, c))
            } else {
                credentials::has_key(&absolute, name)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?
            };
            if !ok {
                return Err(DevCodeError::Config(format!(
                    "no stored credential for {name}"
                )));
            }
            crate::settings::set_active_slot(&absolute, Some(name))
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            Ok(vec![format!("active {name}")])
        }
        cli::AuthCommand::Logout { name } => {
            credentials::remove_key(&absolute, name)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            if let Some(connector) = name.strip_suffix(":oauth") {
                auth::delete_oauth_for(&absolute, connector)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
            let settings = crate::settings::load_user_settings(&absolute)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            if settings.active_slot.as_deref() == Some(name.as_str()) {
                crate::settings::set_active_slot(&absolute, None)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
            Ok(Vec::new())
        }
        cli::AuthCommand::Login {
            name,
            with_stdin,
            oauth,
            device,
            client_id,
            auth_url,
            token_url,
            device_url,
        } => {
            let configured = resolve_config(root, cli)
                .map_err(|e| DevCodeError::Config(e.to_string()))?
                .provider
                .and_then(|p| p.connector);
            let name = name
                .clone()
                .or_else(|| cli.provider.clone())
                .or(configured)
                .ok_or_else(|| DevCodeError::Config("connector name required".into()))?;
            if *oauth || *device {
                let overrides = auth::OAuthOverrides {
                    client_id: client_id.clone(),
                    authorize_url: auth_url.clone(),
                    token_url: token_url.clone(),
                    device_auth_url: device_url.clone(),
                    ..Default::default()
                };
                let client = auth::OAuthClient::for_connector(&name, &overrides)
                    .map_err(DevCodeError::Config)?;
                if *device {
                    auth::login_oauth_device(
                        &absolute,
                        &name,
                        &client,
                        |prompt| {
                            if let Some(full) = &prompt.verification_uri_complete {
                                eprintln!(
                                    "Open {} (or visit {} and enter code: {})",
                                    full, prompt.verification_uri, prompt.user_code
                                );
                            } else {
                                eprintln!(
                                    "Visit {} and enter code: {}",
                                    prompt.verification_uri, prompt.user_code
                                );
                            }
                        },
                        None,
                    )
                    .map_err(DevCodeError::Config)?;
                } else {
                    let pkce =
                        auth::generate_pkce().map_err(|e| DevCodeError::Config(e.to_string()))?;
                    let stdin = std::io::stdin();
                    let no_browser =
                        *with_stdin || !std::env::var("NO_BROWSER").unwrap_or_default().is_empty();
                    if !no_browser && stdin.is_terminal() {
                        let server = auth::LoopbackServer::bind()
                            .map_err(|e| DevCodeError::Config(e.to_string()))?;
                        let redirect_uri = server.redirect_uri.clone();
                        let url = auth::authorize_url_for(&client, &pkce, &redirect_uri);
                        eprintln!(
                            "Opening browser for {name} login. If it does not open, visit:\n{url}"
                        );
                        auth::open_browser(&url);
                        let code = server
                            .wait_for_code(&pkce.state, std::time::Duration::from_secs(300))
                            .map_err(DevCodeError::Config)?;
                        auth::login_oauth_with_redirect(
                            &absolute,
                            &name,
                            &code,
                            &pkce,
                            &client,
                            &redirect_uri,
                        )
                        .map_err(DevCodeError::Config)?;
                    } else {
                        let url = auth::authorize_url_for(&client, &pkce, &client.redirect_uri);
                        eprintln!("Visit this URL, then paste the authorization code:\n{url}");
                        if !*with_stdin {
                            if !stdin.is_terminal() {
                                return Err(DevCodeError::Config(
                                    "use --with-stdin when no TTY is available".into(),
                                ));
                            }
                            guard::tty::discard_pending_input()
                                .map_err(|e| DevCodeError::Config(e.to_string()))?;
                        }
                        let mut code = String::new();
                        stdin
                            .lock()
                            .read_line(&mut code)
                            .map_err(|e| DevCodeError::Config(e.to_string()))?;
                        let code = code.trim();
                        if code.is_empty() {
                            return Err(DevCodeError::Config(
                                "authorization code cannot be empty".into(),
                            ));
                        }
                        auth::login_oauth_with_redirect(
                            &absolute,
                            &name,
                            code,
                            &pkce,
                            &client,
                            &client.redirect_uri,
                        )
                        .map_err(DevCodeError::Config)?;
                    }
                }
                let file = auth::oauth_file(&name);
                let slot = auth::oauth_slot(&name);
                return Ok(vec![format!(
                    "saved {name} oauth tokens to {file} (active for {name} when no API key is set, or via `devcode auth switch {slot}`)"
                )]);
            }
            credentials::ensure_api_key_slot_allowed(&name).map_err(DevCodeError::Config)?;
            let stdin = std::io::stdin();
            let key = if *with_stdin {
                let mut key = String::new();
                stdin
                    .lock()
                    .read_line(&mut key)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                key.trim_end_matches(['\r', '\n']).to_string()
            } else if stdin.is_terminal() {
                guard::tty::read_secret().map_err(|e| DevCodeError::Config(e.to_string()))?
            } else {
                return Err(DevCodeError::Config(
                    "use --with-stdin when no TTY is available".into(),
                ));
            };
            if key.is_empty() {
                return Err(DevCodeError::Config("API key cannot be empty".into()));
            }
            credentials::set_key(&absolute, &name, &key)
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            Ok(Vec::new())
        }
    }
}
