//! Sage's Git starts without the person's global and system config. Git for
//! Windows sets `core.autocrlf` there, and without it every line of a file
//! with Windows line endings reads as changed. So the two line ending
//! settings, which cannot name a program, are read from there and pinned with
//! `-c`, unless the repository sets them itself. They are read again when the
//! repository's own config changes.

use super::credential_helpers::host_config;

const KEYS: [&str; 2] = ["core.autocrlf", "core.eol"];

/// `repository_keys` holds the NUL-separated names the repository sets.
pub(super) async fn overrides(repository_keys: &[u8]) -> Vec<String> {
    let missing = KEYS.into_iter().filter(|key| {
        !repository_keys
            .split(|byte| *byte == 0)
            .any(|listed| listed.eq_ignore_ascii_case(key.as_bytes()))
    });
    let missing = missing.collect::<Vec<_>>();
    if missing.is_empty() {
        return Vec::new();
    }
    let Ok((system, global)) = host_config().await else {
        return Vec::new();
    };
    missing
        .into_iter()
        .filter_map(|key| {
            let value = [&global, &system]
                .into_iter()
                .find_map(|listing| last_value(listing, key))?;
            Some(format!("{key}={}", accepted(key, &value)?))
        })
        .collect()
}

/// A key listed without a value means `true`.
fn last_value(listing: &[u8], key: &str) -> Option<String> {
    let text = String::from_utf8_lossy(listing);
    text.rsplit('\0')
        .map(|record| record.split_once('\n').unwrap_or((record, "true")))
        .find(|(listed, _)| listed.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.to_ascii_lowercase())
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
