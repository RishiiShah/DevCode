pub fn is_sensitive_env_var(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    let key = upper.as_str();
    key.starts_with("AWS_")
        || key.starts_with("SSH_")
        || [
            "API_KEY",
            "TOKEN",
            "SECRET",
            "PASSWORD",
            "PRIVATE_KEY",
            "JWT",
        ]
        .iter()
        .any(|suffix| {
            key.strip_suffix(suffix)
                .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('_'))
        })
        || key == "DATABASE_URL"
}

pub fn strip_env<I, K, V>(vars: I) -> Vec<(K, V)>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<std::ffi::OsStr>,
{
    vars.into_iter()
        .filter(|(k, _)| !is_sensitive_env_var(&k.as_ref().to_string_lossy()))
        .collect()
}
