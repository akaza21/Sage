use std::path::Path;

use sage_core::error::{AppError, AppResult};

use crate::process::persons_config::PersonsConfig;

const REQUIRED: [&str; 2] = ["user.name", "user.email"];
const KEYS: [&str; 6] = [
    REQUIRED[0],
    REQUIRED[1],
    "author.name",
    "author.email",
    "committer.name",
    "committer.email",
];
const MAX_IDENTITY_BYTES: usize = 512;

/// The name and email Git would use here, as values for `-c`.
pub(crate) async fn overrides(root: &Path) -> AppResult<Vec<String>> {
    let config = PersonsConfig::read(root).await?;
    KEYS.into_iter()
        .filter_map(|key| Some((key, config.value(key)?)))
        .map(|(key, value)| {
            let usable = !value.is_empty()
                && value.len() <= MAX_IDENTITY_BYTES
                && !value
                    .chars()
                    .any(|c| c.is_control() || c == char::REPLACEMENT_CHARACTER);
            usable.then(|| format!("{key}={value}")).ok_or_else(|| {
                AppError::InvalidRequest(format!(
                    "The {key} in your Git settings can't be used for a commit."
                ))
            })
        })
        .collect()
}

pub(crate) async fn required(root: &Path) -> AppResult<Vec<String>> {
    let found = overrides(root).await?;
    match REQUIRED
        .into_iter()
        .find(|key| !found.iter().any(|value| value.starts_with(key)))
    {
        Some(key) => Err(AppError::InvalidRequest(format!(
            "Git doesn't know who commits. Set {key} once: git config --global {key} \"…\""
        ))),
        None => Ok(found),
    }
}
