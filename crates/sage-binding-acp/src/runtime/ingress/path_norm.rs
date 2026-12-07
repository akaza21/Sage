use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

const PATH_BYTES_MAX: usize = 16_384;

pub(in super::super) fn normalize_acp_path_lexical(raw: &str) -> Option<PathBuf> {
    if raw.is_empty()
        || raw.len() > PATH_BYTES_MAX
        || raw.bytes().any(|b| b == 0)
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    let mut text = raw.to_owned();
    let had_file_scheme = if let Some(rest) = strip_file_scheme(&text) {
        text = rest;
        true
    } else {
        false
    };
    if had_file_scheme || has_percent_drive_colon(&text) {
        text = percent_decode_utf8(&text)?;
    }
    if text.bytes().any(|b| b == 0) || text.chars().any(char::is_control) {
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
    if starts_with_windows_drive(&text) {
        let mut chars = text.chars();
        let drive = chars.next()?.to_ascii_uppercase();
        let rest: String = chars.map(|ch| if ch == '/' { '\\' } else { ch }).collect();
        text = format!("{drive}{rest}");
        let path = PathBuf::from(&text);
        if text.split('\\').any(|part| part == "..")
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return None;
        }
        return Some(path);
    }
    let path = PathBuf::from(&text);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return None;
    }
    Some(path)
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
    let Some(a) = left.to_str().and_then(normalize_acp_path) else {
        return false;
    };
    let Some(b) = right.to_str().and_then(normalize_acp_path) else {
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
            let mut chars = text.chars();
            if let Some(drive) = chars.next() {
                let mut normalized = format!("{}{}", drive.to_ascii_uppercase(), chars.as_str());
                while normalized.len() > 3 && normalized.ends_with('\\') {
                    normalized.pop();
                }
                return PathBuf::from(normalized);
            }
        }
        stripped
    }
    #[cfg(not(windows))]
    {
        if let Some(text) = resolved.to_str() {
            if starts_with_windows_drive(text) {
                let mut normalized = text.to_owned();
                while normalized.len() > 3 && normalized.ends_with('\\') {
                    normalized.pop();
                }
                return PathBuf::from(normalized);
            }
            let trimmed = text.trim_end_matches('/');
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        resolved
    }
}

fn strip_file_scheme(raw: &str) -> Option<String> {
    let rest = raw
        .strip_prefix("file://")
        .or_else(|| raw.strip_prefix("FILE://"))?;
    if let Some(local) = rest.strip_prefix("localhost/") {
        return Some(format!("/{local}"));
    }
    if rest.starts_with('/') {
        return Some(rest.to_owned());
    }
    None
}

fn has_percent_drive_colon(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 5
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b'%'
        && bytes[3] == b'3'
        && matches!(bytes[4], b'a' | b'A')
}

fn starts_with_windows_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_digit(bytes[i + 1])?;
            let lo = hex_digit(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_uri_percent_and_verbatim_spellings_to_match() {
        let bare = normalize_acp_path(r"D:\nonexistent-sage-norm\repo").expect("bare");
        let slash = normalize_acp_path("d:/nonexistent-sage-norm/repo/").expect("slash");
        let percent = normalize_acp_path("/d%3A/nonexistent-sage-norm/repo").expect("percent");
        let file_uri =
            normalize_acp_path("file:///d%3a/nonexistent-sage-norm/repo").expect("file uri");
        let verbatim = normalize_acp_path(r"\\?\D:\nonexistent-sage-norm\repo").expect("verbatim");
        assert_eq!(bare, PathBuf::from(r"D:\nonexistent-sage-norm\repo"));
        assert_eq!(slash, bare);
        assert_eq!(percent, bare);
        assert_eq!(file_uri, bare);
        assert_eq!(verbatim, bare);
        assert!(same_workspace_path(
            Path::new(r"D:\nonexistent-sage-norm\repo"),
            Path::new("/d%3A/NonExistent-Sage-Norm/repo"),
        ));
    }

    #[test]
    fn rejects_unc_parent_traversal_and_control_characters() {
        assert!(normalize_acp_path(r"\\server\share\repo").is_none());
        assert!(normalize_acp_path("//server/share/repo").is_none());
        assert!(normalize_acp_path(r"\\?\UNC\server\share").is_none());
        assert!(normalize_acp_path(r"D:\Sage\..\other").is_none());
        assert!(normalize_acp_path("/d%3A/Sage\0evil").is_none());
        assert!(normalize_acp_path("/d%3A/Sage\nevil").is_none());
        assert!(normalize_acp_path("relative/path").is_none());
    }

    #[test]
    fn drive_paths_reject_every_parent_spelling_before_resolution() {
        for raw in [
            r"D:\Sage\..\other",
            r"d:\Sage\..",
            "d:/Sage/../other",
            "/d%3A/Sage/../other",
            "file:///d%3a/Sage/%2E%2E/other",
            r"\\?\D:\Sage\..\other",
        ] {
            assert!(
                normalize_acp_path_lexical(raw).is_none(),
                "{raw} was admitted"
            );
            assert!(normalize_acp_path(raw).is_none(), "{raw} was admitted");
        }
        assert_eq!(
            normalize_acp_path_lexical(r"d:\Sage\..dots\..."),
            Some(PathBuf::from(r"D:\Sage\..dots\..."))
        );
    }

    #[test]
    fn drive_paths_lose_trailing_separators_but_keep_the_drive_root() {
        assert_eq!(
            canonical_or_clean(PathBuf::from(r"D:\nonexistent-sage-norm\repo\\")),
            PathBuf::from(r"D:\nonexistent-sage-norm\repo")
        );
        assert_eq!(
            normalize_acp_path("d:/nonexistent-sage-norm/repo//"),
            Some(PathBuf::from(r"D:\nonexistent-sage-norm\repo"))
        );
        assert_eq!(
            canonical_or_clean(PathBuf::from(r"q:\nonexistent-sage-norm\")),
            PathBuf::from(r"Q:\nonexistent-sage-norm")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn posix_hosts_keep_drive_roots_and_trim_posix_trailing_slashes() {
        assert_eq!(
            canonical_or_clean(PathBuf::from(r"D:\\\")),
            PathBuf::from(r"D:\")
        );
        assert_eq!(
            canonical_or_clean(PathBuf::from("/nonexistent-sage-norm/repo//")),
            PathBuf::from("/nonexistent-sage-norm/repo")
        );
        assert_eq!(
            normalize_acp_path_lexical(r"D:\Sage\..\other"),
            None,
            "a backslash parent is not a POSIX component but must still be rejected"
        );
    }
}
