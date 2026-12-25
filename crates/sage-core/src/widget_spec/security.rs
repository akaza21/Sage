//! Security filters for Tier 1 widget text fields (NUL, `file://`/`smb://`, script URIs, UNC).

use super::types::WidgetSpecError;

pub(super) fn check_safe_string(field: &'static str, value: &str) -> Result<(), WidgetSpecError> {
    let unsafe_content = |reason| Err(WidgetSpecError::UnsafeContent { field, reason });
    if value.contains('\0') {
        return unsafe_content("NUL byte is not permitted");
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
        return unsafe_content("local file/script URI scheme is not permitted");
    }
    if contains_unc_path(value) || contains_unc_path(&lower) {
        return unsafe_content("Windows UNC path is not permitted");
    }
    Ok(())
}

/// What follows each `scheme` that starts a word.
fn after_scheme<'a>(lower: &'a str, scheme: &'a str) -> impl Iterator<Item = &'a str> {
    lower
        .match_indices(scheme)
        .filter(|(start, _)| {
            !lower[..*start].ends_with(|c: char| c.is_ascii_alphanumeric() || "_-.".contains(c))
        })
        .map(|(start, _)| &lower[start + scheme.len()..])
}

/// Rejects bare script URI invocations (`javascript:alert(1)`, `javascript://...`) while
/// allowing ordinary prose containing a space after the colon (e.g. `"JavaScript: 42%"`,
/// `"JavaScript: Node.js"`, `"JavaScript: React; TypeScript: Vue"`, `"JavaScript: done."`).
fn contains_script_uri(lower: &str, scheme: &str) -> bool {
    after_scheme(lower, scheme).any(|after| {
        let rest =
            after.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "_$".contains(c));
        after.starts_with("//")
            || (after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && rest.starts_with(['(', '.', '=', ';', ':']))
    })
}

/// Rejects local file/SMB URI schemes (`file://...`, `file:\\...`, `smb://...`) without
/// rejecting ordinary prose such as `"Config file: /etc/app.toml"`.
fn contains_scheme_ref(lower: &str, scheme: &str) -> bool {
    after_scheme(lower, scheme).any(|after| after.starts_with("//") || after.starts_with("\\\\"))
}

/// Detects Windows UNC and device paths (`\\server\share`, `\\?\...`, `\\.\...`) without
/// rejecting ordinary escaped strings such as `\\n` or `\\t`.
fn contains_unc_path(text: &str) -> bool {
    let is_name = |c: char| c.is_ascii_alphanumeric() || "-._".contains(c);
    text.char_indices()
        .filter_map(|(start, _)| text[start..].strip_prefix(r"\\"))
        .any(|path| {
            let share = path.trim_start_matches(is_name);
            [r"?\", "?/", r".\", "./"]
                .iter()
                .any(|device| path.starts_with(device))
                || (path.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && share.strip_prefix('\\').is_some_and(|share| {
                        !share.is_empty()
                            && !share.starts_with(|c: char| c.is_ascii_whitespace() || c == '\\')
                    }))
        })
}
