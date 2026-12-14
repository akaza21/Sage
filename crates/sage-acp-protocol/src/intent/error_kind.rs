use serde::{Deserialize, Deserializer, Serialize};

use crate::contract::SafeText;

/// What an error item is when it is not the Turn's own failure. An item
/// without a kind is a failure the harness or Sage reported for its Turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    /// A failed attempt the harness retries on its own.
    Attempt,
    /// Information shown on the Turn, such as a capability this session
    /// lacks or a single refused request; the Turn goes on.
    Notice,
}

/// Normalized auth-expiry detail shared between adapter errors and UI formatting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthExpired {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_display_name: Option<SafeText<128>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<SafeText<64>>,
}

/// Structured semantic error reason emitted by bindings so UI formatting never
/// parses harness-specific stack traces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "reasonKind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ErrorReason {
    AuthExpired(AuthExpired),
}

pub(super) fn deserialize_optional<'de, D>(deserializer: D) -> Result<Option<ErrorKind>, D::Error>
where
    D: Deserializer<'de>,
{
    let kind = Option::<String>::deserialize(deserializer)?;
    Ok(kind.as_deref().and_then(|kind| match kind {
        "attempt" => Some(ErrorKind::Attempt),
        "notice" => Some(ErrorKind::Notice),
        _ => None,
    }))
}
