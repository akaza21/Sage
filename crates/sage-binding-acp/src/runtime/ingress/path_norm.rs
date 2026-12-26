use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

const PATH_BYTES_MAX: usize = 16_384;

pub(in super::super) fn normalize_acp_path_lexical(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.len() > PATH_BYTES_MAX || raw.contains(char::is_control) {
        return None;
    }
    let from_uri = strip_file_scheme(raw);
    let decode = from_uri.is_some() || has_percent_drive_colon(raw);
    let mut text = from_uri.unwrap_or_else(|| raw.to_owned());
    if decode {
        text = percent_decode_utf8(&text)?;
    }
    if text.contains(char::is_control) {
        return None;
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        if !starts_with_windows_drive(rest) {
            return None;
        }
        text = rest.to_owned();
    }
    if text.starts_with(r"\\") || text.starts_with("//") {
        return None;
    }
    if let Some(rest) = text.strip_prefix('/')
        && starts_with_windows_drive(rest)
    {
        text = rest.to_owned();
    }
    let drive = starts_with_windows_drive(&text);
    if drive {
        text[..1].make_ascii_uppercase();
        text = text.replace('/', "\\");
        if text.split('\\').any(|part| part == "..") {
            return None;
        }
    }
    let path = PathBuf::from(text);
    let climbs = path
        .components()
        .any(|part| matches!(part, Component::ParentDir));
    (!climbs && (drive || path.is_absolute())).then_some(path)
}

pub(super) fn normalized_wire_path(raw: &str) -> Cow<'_, str> {
    match normalize_acp_path_lexical(raw).and_then(|path| path.into_os_string().into_string().ok())
    {
        Some(normalized) => Cow::Owned(normalized),
        None => Cow::Borrowed(raw),
    }
}

pub(in super::super) fn normalize_acp_path(raw: &str) -> Option<PathBuf> {
    normalize_acp_path_lexical(raw).map(canonical_or_clean)
}

pub(in super::super) fn same_workspace_path(left: &Path, right: &Path) -> bool {
    let normalized = |path: &Path| path.to_str().and_then(normalize_acp_path);
    let (Some(a), Some(b)) = (normalized(left), normalized(right)) else {
        return false;
    };
    let (Some(a), Some(b)) = (a.to_str(), b.to_str()) else {
        return a == b;
    };
    if cfg!(windows) || (starts_with_windows_drive(a) && starts_with_windows_drive(b)) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn canonical_or_clean(path: PathBuf) -> PathBuf {
    let resolved = std::fs::canonicalize(&path).unwrap_or(path);
    #[cfg(windows)]
    {
        let stripped = sage_core::win32_path::simplified(&resolved);
        if let Some(text) = stripped.to_str()
            && starts_with_windows_drive(text)
        {
            return clean_drive_path(text);
        }
        stripped
    }
    #[cfg(not(windows))]
    {
        if let Some(text) = resolved.to_str() {
            if starts_with_windows_drive(text) {
                return clean_drive_path(text);
            }
            let trimmed = text.trim_end_matches('/');
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        resolved
    }
}

fn clean_drive_path(text: &str) -> PathBuf {
    let mut normalized = text.to_owned();
    normalized[..1].make_ascii_uppercase();
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    PathBuf::from(normalized)
}

fn strip_file_scheme(raw: &str) -> Option<String> {
    let rest = raw
        .strip_prefix("file://")
        .or_else(|| raw.strip_prefix("FILE://"))?;
    let local = rest.strip_prefix("localhost").unwrap_or(rest);
    local.starts_with('/').then(|| local.to_owned())
}

fn has_percent_drive_colon(text: &str) -> bool {
    matches!(text.as_bytes(), [b'/', drive, b'%', b'3', b'a' | b'A', ..] if drive.is_ascii_alphabetic())
}

fn starts_with_windows_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let mut out = Vec::with_capacity(input.len());
    let mut bytes = input.bytes();
    while let Some(byte) = bytes.next() {
        let mut hex_digit = || char::from(bytes.next()?).to_digit(16);
        out.push(match byte {
            b'%' => u8::try_from(hex_digit()? * 16 + hex_digit()?).ok()?,
            _ => byte,
        });
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_uri_percent_and_verbatim_spellings_to_match() {
        for raw in [
            r"D:\nonexistent-sage-norm\repo",
            "d:/nonexistent-sage-norm/repo//",
            "/d%3A/nonexistent-sage-norm/repo",
            "file:///d%3a/nonexistent-sage-norm/repo",
            r"\\?\D:\nonexistent-sage-norm\repo",
        ] {
            assert_eq!(
                normalize_acp_path(raw),
                Some(PathBuf::from(r"D:\nonexistent-sage-norm\repo")),
                "{raw}"
            );
        }
        assert!(same_workspace_path(
            Path::new(r"D:\nonexistent-sage-norm\repo"),
            Path::new("/d%3A/NonExistent-Sage-Norm/repo"),
        ));
    }

    #[test]
    fn rejects_unc_relative_control_character_and_every_parent_spelling() {
        for raw in [
            r"\\server\share\repo",
            "//server/share/repo",
            r"\\?\UNC\server\share",
            "relative/path",
            "/d%3A/Sage\0evil",
            r"D:\Sage\..\other",
            r"d:\Sage\..",
            "/d%3A/Sage/../other",
            "file:///d%3a/Sage/%2E%2E/other",
            r"\\?\D:\Sage\..\other",
        ] {
            assert!(normalize_acp_path(raw).is_none(), "{raw} was admitted");
        }
        assert!(normalize_acp_path_lexical(r"D:\Sage\..\other").is_none());
        assert_eq!(
            normalize_acp_path_lexical(r"d:\Sage\..dots\..."),
            Some(PathBuf::from(r"D:\Sage\..dots\..."))
        );
    }
}
