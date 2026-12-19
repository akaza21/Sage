//! Per-appearance theme colors (`ThemeColors`), their `#RRGGBB` admission rules, and the
//! one-time default-accent migration to the canonical Blue accent.

use sage_core::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};

/// Canonical default accents: Blue in both appearances. Green stays reserved for Git
/// additions, diff `+` lines, and pass indicators.
const DEFAULT_DARK_ACCENT: &str = "#4B8CE6";
const DEFAULT_LIGHT_ACCENT: &str = "#2563EB";

/// Accent schema version written by every save. Profiles saved before it (`0`) still carry
/// pre-Blue defaults, which `migrate_default_accents` upgrades exactly once.
pub(super) const ACCENT_VERSION: u8 = 1;

/// Pre-Blue stored defaults: the legacy sky-blue defaults, the Emerald accent, and the
/// Linear Charcoal / Light Indigo built-in defaults.
const LEGACY_DARK_DEFAULTS: [&str; 4] = ["#3898EC", "#4C9DF3", "#34D399", "#5E6AD2"];
const LEGACY_LIGHT_DEFAULTS: [&str; 2] = ["#059669", "#4F5BD5"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeColors {
    pub preset: String,
    pub background: String,
    pub foreground: String,
    pub accent: String,
}

impl ThemeColors {
    pub(crate) fn default_dark() -> Self {
        Self {
            preset: "warm".to_owned(),
            background: "#151514".to_owned(),
            foreground: "#F4F3EF".to_owned(),
            accent: DEFAULT_DARK_ACCENT.to_owned(),
        }
    }

    pub(crate) fn default_light() -> Self {
        Self {
            preset: "default".to_owned(),
            background: "#FFFFFF".to_owned(),
            foreground: "#111114".to_owned(),
            accent: DEFAULT_LIGHT_ACCENT.to_owned(),
        }
    }
}

/// Upgrades pre-Blue default accents (legacy sky blue, Emerald, Indigo) to Blue for profiles saved
/// before `ACCENT_VERSION`; an accent re-picked after the upgrade is saved at the current
/// version and kept as chosen.
pub(super) fn migrate_default_accents(
    accent_version: u8,
    dark: &mut ThemeColors,
    light: &mut ThemeColors,
) {
    if accent_version >= ACCENT_VERSION {
        return;
    }
    if LEGACY_DARK_DEFAULTS.contains(&dark.accent.as_str()) {
        DEFAULT_DARK_ACCENT.clone_into(&mut dark.accent);
    }
    if LEGACY_LIGHT_DEFAULTS.contains(&light.accent.as_str()) {
        DEFAULT_LIGHT_ACCENT.clone_into(&mut light.accent);
    }
}

fn validate_hex(value: &str) -> AppResult<String> {
    let bytes = value.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(AppError::InvalidRequest(
            "theme color must be a #RRGGBB hex value".into(),
        ));
    }
    Ok(value.to_ascii_uppercase())
}

pub(super) fn validate_colors(colors: ThemeColors) -> AppResult<ThemeColors> {
    let preset = colors.preset.trim();
    if preset.is_empty()
        || preset.len() > 32
        || !preset
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b' '))
    {
        return Err(AppError::InvalidRequest(
            "theme preset name is outside the supported format".into(),
        ));
    }
    Ok(ThemeColors {
        preset: preset.to_owned(),
        background: validate_hex(&colors.background)?,
        foreground: validate_hex(&colors.foreground)?,
        accent: validate_hex(&colors.accent)?,
    })
}
