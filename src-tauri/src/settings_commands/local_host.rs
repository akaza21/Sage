//! Typed read-only local machine name for the Agent rail host indicator.

use serde::Serialize;

const MAX_HOST_NAME_CHARS: usize = 64;
const FALLBACK_HOST_NAME: &str = "This computer";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalHostInfo {
    pub(crate) host_name: String,
}

fn sanitize_host_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_HOST_NAME_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn read_unix_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let file = std::fs::File::open("/etc/hostname").ok()?;
        let mut raw = String::new();
        file.take(256).read_to_string(&mut raw).ok()?;
        sanitize_host_name(&raw)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub(crate) fn resolve_local_host_name() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key)
            && let Some(name) = sanitize_host_name(&value)
        {
            return name;
        }
    }
    if let Some(name) = read_unix_hostname() {
        return name;
    }
    FALLBACK_HOST_NAME.to_owned()
}

/// Returns the bounded local device name for display in the sidebar host badge.
#[tauri::command]
pub(crate) async fn get_local_host_info() -> LocalHostInfo {
    tauri::async_runtime::spawn_blocking(|| LocalHostInfo {
        host_name: resolve_local_host_name(),
    })
    .await
    .unwrap_or_else(|_| LocalHostInfo {
        host_name: FALLBACK_HOST_NAME.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_name_sanitizes_control_characters_and_bounds_length() {
        assert_eq!(sanitize_host_name("  \n\t "), None);
        assert_eq!(
            sanitize_host_name("  workstation\x07-01\n"),
            Some("workstation-01".to_owned())
        );
        let long = "a".repeat(90);
        assert_eq!(sanitize_host_name(&long).unwrap().chars().count(), 64);
    }

    #[test]
    fn resolve_local_host_name_always_returns_non_empty_display_name() {
        assert!(!resolve_local_host_name().trim().is_empty());
    }
}
