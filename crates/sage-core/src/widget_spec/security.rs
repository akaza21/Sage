//! Security filters for Tier 1 widget text fields (NUL, `file://`/`smb://`, script URIs, UNC).

use super::types::WidgetSpecError;

pub(super) fn bounds(field: &'static str, message: impl Into<String>) -> WidgetSpecError {
    WidgetSpecError::BoundsViolation {
        field,
        message: message.into(),
    }
}

pub(super) fn validate_opt_text(
    field: &'static str,
    value: Option<&str>,
    max: usize,
) -> Result<(), WidgetSpecError> {
    match value {
        Some(v) => validate_text(field, v, max),
        None => Ok(()),
    }
}

pub(super) fn validate_req_text(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), WidgetSpecError> {
    if value.trim().is_empty() {
        return Err(bounds(field, "must not be empty"));
    }
    validate_text(field, value, max)
}

pub(super) fn validate_text(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), WidgetSpecError> {
    if value.chars().count() > max {
        return Err(bounds(field, format!("exceeds {max} characters")));
    }
    check_safe_string(field, value)
}

pub(super) fn check_safe_string(field: &'static str, value: &str) -> Result<(), WidgetSpecError> {
    if value.contains('\0') {
        return Err(WidgetSpecError::UnsafeContent {
            field,
            reason: "NUL byte is not permitted",
        });
    }
    let lower: String = value
        .chars()
        .filter(|c| !c.is_ascii_control())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if contains_scheme_ref(&lower, "file:")
        || contains_scheme_ref(&lower, "smb:")
        || contains_script_uri(&lower, "javascript:")
        || contains_script_uri(&lower, "vbscript:")
    {
        return Err(WidgetSpecError::UnsafeContent {
            field,
            reason: "local file/script URI scheme is not permitted",
        });
    }
    if contains_unc_path(value) || contains_unc_path(&lower) {
        return Err(WidgetSpecError::UnsafeContent {
            field,
            reason: "Windows UNC path is not permitted",
        });
    }
    Ok(())
}

/// Rejects bare script URI invocations (`javascript:alert(1)`, `javascript://...`) while
/// allowing ordinary prose containing a space after the colon (e.g. `"JavaScript: 42%"`,
/// `"JavaScript: Node.js"`, `"JavaScript: React; TypeScript: Vue"`, `"JavaScript: done."`).
fn contains_script_uri(lower: &str, scheme: &str) -> bool {
    let bytes = lower.as_bytes();
    let needle = scheme.as_bytes();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'_' | b'-' | b'.'));
            if prev_ok {
                let after = &lower[i + needle.len()..];
                if after.starts_with("//") {
                    return true;
                }
                let ab = after.as_bytes();
                if let Some(&first) = ab.first()
                    && (first.is_ascii_alphabetic() || first == b'_')
                {
                    let ident_len = ab
                        .iter()
                        .take_while(|&&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
                        .count();
                    let rest = &after[ident_len..];
                    if rest.starts_with(['(', '.', '=', ';', ':']) {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

/// Rejects local file/SMB URI schemes (`file://...`, `file:\\...`, `smb://...`) without
/// rejecting ordinary prose such as `"Config file: /etc/app.toml"`.
fn contains_scheme_ref(lower: &str, scheme: &str) -> bool {
    let bytes = lower.as_bytes();
    let needle = scheme.as_bytes();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'_' | b'-' | b'.'));
            if prev_ok {
                let after = &lower[i + needle.len()..];
                if after.starts_with("//") || after.starts_with("\\\\") {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Detects Windows UNC and device paths (`\\server\share`, `\\?\...`, `\\.\...`) without
/// rejecting ordinary escaped strings such as `\\n` or `\\t`.
fn contains_unc_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'\\' && bytes[i + 1] == b'\\' {
            let next = bytes[i + 2];
            if matches!(next, b'?' | b'.') && matches!(bytes[i + 3], b'\\' | b'/') {
                return true;
            }
            if next.is_ascii_alphanumeric() {
                let mut j = i + 2;
                while j < bytes.len()
                    && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'.' | b'_'))
                {
                    j += 1;
                }
                if j + 1 < bytes.len()
                    && bytes[j] == b'\\'
                    && !bytes[j + 1].is_ascii_whitespace()
                    && bytes[j + 1] != b'\\'
                {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}
