pub fn is_sensitive_env_var(key: &str) -> bool {
    key.starts_with("AWS_")
        || key.starts_with("SSH_")
        || ["API_KEY", "TOKEN", "SECRET", "PASSWORD", "PRIVATE_KEY"]
            .iter()
            .any(|suffix| {
                key.strip_suffix(suffix)
                    .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('_'))
            })
}

pub fn strip_env<I, K, V>(vars: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    vars.into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .filter(|(k, _)| !is_sensitive_env_var(k))
        .collect()
}
