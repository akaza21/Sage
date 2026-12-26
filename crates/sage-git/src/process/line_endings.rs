//! Sage's Git starts without the person's global and system config. Git for
//! Windows sets `core.autocrlf` there, and without it every line of a file
//! with Windows line endings reads as changed. So the two line ending
//! settings, which cannot name a program, are read from there and pinned with
//! `-c`, unless the repository sets them itself. They are read again when the
//! repository's own config changes.

use std::path::Path;

use super::{persons_config::PersonsConfig, repository_config::AdmittedRepository};

const KEYS: [&str; 2] = ["core.autocrlf", "core.eol"];

/// `repository_keys` holds the NUL-separated names the repository sets.
pub(super) async fn overrides(
    root: &Path,
    repository: &AdmittedRepository,
    repository_keys: &[u8],
    check_fsmonitor: bool,
) -> (Vec<String>, bool) {
    let missing = KEYS
        .into_iter()
        .filter(|key| {
            !repository_keys
                .split(|byte| *byte == 0)
                .any(|listed| listed.eq_ignore_ascii_case(key.as_bytes()))
        })
        .collect::<Vec<_>>();
    if missing.is_empty() && !check_fsmonitor {
        return (Vec::new(), false);
    }
    let Some(config) = PersonsConfig::read_admitted(root, repository).await else {
        return (Vec::new(), false);
    };
    let line_endings = missing
        .into_iter()
        .filter_map(|key| {
            let value = accepted(key, &config.value(key)?.to_ascii_lowercase())?;
            Some(format!("{key}={value}"))
        })
        .collect();
    let allow_fsmonitor = check_fsmonitor
        && config.value("core.fsmonitor").is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "true" | "yes" | "on" | "1"
            )
        });
    (line_endings, allow_fsmonitor)
}

fn accepted(key: &str, value: &str) -> Option<&'static str> {
    match (key, value) {
        ("core.autocrlf", "input") => Some("input"),
        ("core.autocrlf", "true" | "yes" | "on" | "1") => Some("true"),
        ("core.autocrlf", "false" | "no" | "off" | "0" | "") => Some("false"),
        ("core.eol", "lf") => Some("lf"),
        ("core.eol", "crlf") => Some("crlf"),
        ("core.eol", "native") => Some("native"),
        _ => None,
    }
}

#[cfg(test)]
#[path = "line_endings_tests.rs"]
mod tests;
