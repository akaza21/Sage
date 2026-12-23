use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::process::credential_helpers::{host_config, last_value};

const KEYS: [&str; 2] = ["user.name", "user.email"];
const MAX_IDENTITY_BYTES: usize = 512;

/// `user.name` and `user.email` as `-c` values: the repository's own, else
/// the person's. A value that is set nowhere is `None`.
pub(crate) async fn overrides(workspace: &Workspace) -> AppResult<[Option<String>; 2]> {
    let mut values = [None, None];
    for (key, value) in KEYS.into_iter().zip(&mut values) {
        *value = repository_value(workspace, key).await?;
    }
    if values.contains(&None)
        && let Ok((system, global)) = host_config().await
    {
        for (key, value) in KEYS.into_iter().zip(&mut values) {
            if value.is_none() {
                *value = last_value(&global, key).or_else(|| last_value(&system, key));
            }
        }
    }
    for (key, value) in KEYS.into_iter().zip(&mut values) {
        if let Some(value) = value {
            if value.is_empty()
                || value.len() > MAX_IDENTITY_BYTES
                || value
                    .chars()
                    .any(|c| c.is_control() || c == char::REPLACEMENT_CHARACTER)
            {
                return Err(AppError::InvalidRequest(format!(
                    "The {key} in your Git settings can't be used for a commit."
                )));
            }
            *value = format!("{key}={value}");
        }
    }
    Ok(values)
}

pub(crate) async fn required(workspace: &Workspace) -> AppResult<[String; 2]> {
    let missing = |key: &str| {
        AppError::InvalidRequest(format!(
            "Git doesn't know who commits. Set {key} once: git config --global {key} \"…\""
        ))
    };
    let [name, email] = overrides(workspace).await?;
    Ok([
        name.ok_or_else(|| missing(KEYS[0]))?,
        email.ok_or_else(|| missing(KEYS[1]))?,
    ])
}

async fn repository_value(workspace: &Workspace, key: &str) -> AppResult<Option<String>> {
    let output = crate::workspace::run_git(
        workspace,
        &["config", "--local", "--no-includes", "--get", key],
        MAX_IDENTITY_BYTES + 2,
    )
    .await?;
    if output.exit_code() == Some(1) {
        return Ok(None);
    }
    crate::ensure_success(&output)?;
    let value = String::from_utf8(output.stdout)
        .map_err(|_| AppError::InvalidRequest(format!("The repository's {key} is not UTF-8.")))?;
    Ok(Some(value.trim_end_matches(['\r', '\n']).to_owned()))
}
