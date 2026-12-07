use serde::{Deserialize, Serialize};
use url::Url;

use super::PinnedAppError;
use sage_core::browser_url::admit_url;

pub const FILE_NAME: &str = "browser-pinned-apps.sqlite";
pub const MAX_PINNED_APPS: usize = 64;
pub(crate) const MAX_KEEP_ALIVE: usize = 2;
pub(crate) const MAX_TITLE_CHARS: usize = 128;
pub(crate) const MAX_URL_BYTES: usize = 2048;
pub(crate) const MAX_ICON_BYTES: usize = 24 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PinnedAppScope {
    Global,
    Project,
}

impl PinnedAppScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "global" => Some(Self::Global),
            "project" => Some(Self::Project),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PinnedAppAccess {
    Off,
    ReadOnly,
    Interactive,
}

impl PinnedAppAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::ReadOnly => "read_only",
            Self::Interactive => "interactive",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "off" => Some(Self::Off),
            "read_only" | "readOnly" => Some(Self::ReadOnly),
            "interactive" => Some(Self::Interactive),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PinnedAppIconKind {
    Favicon,
    Builtin,
    Monogram,
}

impl PinnedAppIconKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Favicon => "favicon",
            Self::Builtin => "builtin",
            Self::Monogram => "monogram",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "favicon" => Some(Self::Favicon),
            "builtin" => Some(Self::Builtin),
            "monogram" => Some(Self::Monogram),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedAppRecord {
    pub id: String,
    pub title: String,
    pub url: String,
    pub allowed_origin: String,
    pub icon_kind: PinnedAppIconKind,
    pub icon_value: Option<String>,
    pub scope: PinnedAppScope,
    pub project_id: Option<String>,
    pub agent_access: PinnedAppAccess,
    pub keep_alive: bool,
    pub sort_order: i64,
    pub last_active_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Default)]
pub struct PinnedAppPatch {
    pub title: Option<String>,
    pub icon_kind: Option<PinnedAppIconKind>,
    pub icon_value: Option<Option<String>>,
    pub scope: Option<PinnedAppScope>,
    pub project_id: Option<Option<String>>,
    pub agent_access: Option<PinnedAppAccess>,
    pub keep_alive: Option<bool>,
}

pub fn canonical_origin(url: &str) -> Result<(Url, String), PinnedAppError> {
    if url.len() > MAX_URL_BYTES {
        return Err(PinnedAppError::Invalid("pinned app URL exceeds 2048 bytes"));
    }
    let parsed = admit_url(url).map_err(PinnedAppError::Invalid)?;
    let origin = parsed.origin().ascii_serialization();
    if origin == "null" {
        return Err(PinnedAppError::Invalid(
            "pinned app URL has no valid origin",
        ));
    }
    Ok((parsed, origin))
}

pub(crate) fn is_sensitive_origin(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    const SENSITIVE_SUFFIXES: [&str; 10] = [
        "accounts.google.com",
        "login.microsoftonline.com",
        "login.live.com",
        "appleid.apple.com",
        "id.atlassian.com",
        "okta.com",
        "auth0.com",
        "1password.com",
        "bitwarden.com",
        "lastpass.com",
    ];
    SENSITIVE_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

pub fn default_access_for_url(parsed: &Url) -> PinnedAppAccess {
    if parsed.host_str().is_some_and(is_sensitive_origin) {
        PinnedAppAccess::Off
    } else {
        PinnedAppAccess::ReadOnly
    }
}

pub fn sanitize_title(raw: &str, fallback_host: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback_host.chars().take(MAX_TITLE_CHARS).collect()
    } else {
        trimmed.to_owned()
    }
}

pub fn validate_icon(
    kind: PinnedAppIconKind,
    value: Option<String>,
) -> Result<Option<String>, PinnedAppError> {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    match kind {
        PinnedAppIconKind::Favicon => {
            if value.len() <= MAX_ICON_BYTES
                && value.starts_with("data:image/png;base64,iVBORw0KGgo")
            {
                Ok(Some(value))
            } else {
                Err(PinnedAppError::Invalid("invalid pinned app favicon"))
            }
        }
        PinnedAppIconKind::Builtin => {
            if value.len() <= 32
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                Ok(Some(value))
            } else {
                Err(PinnedAppError::Invalid("invalid builtin icon key"))
            }
        }
        PinnedAppIconKind::Monogram => {
            let trimmed = value.trim();
            if trimmed.chars().count() <= 2 && !trimmed.chars().any(char::is_control) {
                Ok(Some(trimmed.to_uppercase()))
            } else {
                Err(PinnedAppError::Invalid("invalid monogram icon"))
            }
        }
    }
}
