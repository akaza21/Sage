use std::path::{Component, Path, PathBuf, Prefix};

use lsp_types::Uri;
use url::Url;

use crate::error::{LspError, Result};

/// Returns `true` if `path` is a Windows UNC share (`\\server\share`) or device
/// namespace path (`\\?\...`, `\\.\...`), or a double-slash network path.
pub fn is_unc_or_device_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\") || text.starts_with("//") {
        return true;
    }
    path.components().any(|comp| {
        matches!(
            comp,
            Component::Prefix(p)
                if matches!(
                    p.kind(),
                    Prefix::UNC(..)
                        | Prefix::VerbatimUNC(..)
                        | Prefix::DeviceNS(..)
                        | Prefix::Verbatim(..)
                )
        )
    })
}

/// Returns `true` if `path` is a Windows device namespace path (`\\?\...` non-UNC,
/// `\\.\...`) rather than an ordinary drive or UNC share path.
fn is_device_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\.\")
        || (text.starts_with(r"\\?\")
            && !text
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case(r"\\?\UNC\")))
    {
        return true;
    }
    path.components().any(|comp| {
        matches!(
            comp,
            Component::Prefix(p) if matches!(p.kind(), Prefix::DeviceNS(..) | Prefix::Verbatim(..))
        )
    })
}

/// Converts a filesystem path into a canonical `lsp_types::Uri`, rejecting UNC
/// and device paths unless explicitly covered by `allowed_roots`.
pub fn path_to_uri(path: &Path) -> Result<Uri> {
    path_to_uri_in_roots(path, &[])
}

/// Converts a filesystem path into a canonical `lsp_types::Uri`, allowing UNC
/// share paths (such as `\\server\share` or `\\wsl.localhost\Distro`) only when
/// lexically inside one of `allowed_roots`.
pub fn path_to_uri_in_roots(path: &Path, allowed_roots: &[&Path]) -> Result<Uri> {
    let simplified = sage_core::win32_path::simplified(path);
    if is_device_path(&simplified) {
        return Err(LspError::InvalidPath(path.to_path_buf()));
    }
    if is_unc_or_device_path(&simplified) && !is_within_allowed_roots(&simplified, allowed_roots) {
        return Err(LspError::InvalidPath(path.to_path_buf()));
    }
    let for_url = strip_verbatim_unc_for_url(&simplified);
    let url = Url::from_file_path(for_url.as_ref())
        .map_err(|()| LspError::InvalidPath(path.to_path_buf()))?;
    let canonical = canonicalize_file_url_str(url.as_str());
    canonical
        .parse::<Uri>()
        .map_err(|err| LspError::InvalidUri(format!("{canonical}: {err}")))
}

/// Converts an `lsp_types::Uri` back into a local filesystem `PathBuf`, rejecting
/// non-localhost hosts and UNC/device paths before any filesystem access, and
/// normalizing Windows drive letters to uppercase (`C:\...`).
pub fn uri_to_path(uri: &Uri) -> Result<PathBuf> {
    uri_to_path_in_roots(uri, &[])
}

/// Converts an `lsp_types::Uri` back into a filesystem `PathBuf`, allowing UNC
/// share URIs (such as `file://wsl.localhost/...`) only when lexically inside
/// one of `allowed_roots`.
pub fn uri_to_path_in_roots(uri: &Uri, allowed_roots: &[&Path]) -> Result<PathBuf> {
    let raw_str = uri.as_str();
    let parsed_raw =
        Url::parse(raw_str).map_err(|err| LspError::InvalidUri(format!("{raw_str}: {err}")))?;
    if parsed_raw.scheme() != "file" {
        return Err(LspError::InvalidUri(format!(
            "unsupported non-file URI scheme: {}",
            parsed_raw.scheme()
        )));
    }
    let has_remote_host = parsed_raw
        .host_str()
        .is_some_and(|host| !host.is_empty() && !host.eq_ignore_ascii_case("localhost"));
    if has_remote_host && allowed_roots.is_empty() {
        return Err(LspError::InvalidUri(format!(
            "non-local file URI host rejected: {}",
            parsed_raw.host_str().unwrap_or_default()
        )));
    }

    let normalized = canonicalize_file_url_str(raw_str);
    let parsed = Url::parse(&normalized)
        .map_err(|err| LspError::InvalidUri(format!("{normalized}: {err}")))?;
    let raw = parsed
        .to_file_path()
        .map_err(|()| LspError::InvalidUri(normalized.clone()))?;
    if is_device_path(&raw) {
        return Err(LspError::InvalidUri(format!(
            "device path rejected: {}",
            raw.display()
        )));
    }
    let simplified = sage_core::win32_path::simplified(&raw);
    if is_device_path(&simplified) {
        return Err(LspError::InvalidUri(format!(
            "device path rejected: {}",
            simplified.display()
        )));
    }
    if (has_remote_host || is_unc_or_device_path(&raw) || is_unc_or_device_path(&simplified))
        && !is_within_allowed_roots(&simplified, allowed_roots)
    {
        return Err(LspError::InvalidUri(format!(
            "UNC or device path rejected: {}",
            simplified.display()
        )));
    }
    Ok(normalize_windows_drive_path(&simplified))
}

/// Normalizes an `lsp_types::Uri` into its canonical form (`file:///c:/...` on Windows).
pub fn normalize_uri(uri: &Uri) -> Result<Uri> {
    let canonical = canonical_uri_key(uri);
    canonical
        .parse::<Uri>()
        .map_err(|err| LspError::InvalidUri(format!("{canonical}: {err}")))
}

/// Returns a stable comparison key for `uri`, canonicalizing scheme, `localhost`
/// host, Windows drive-letter casing, percent-encoded drive colons (`%3A`), and
/// safe ASCII path characters (`@+()!,` etc.).
pub fn canonical_uri_key(uri: &Uri) -> String {
    canonical_uri_str_key(uri.as_str())
}

/// String-level canonicalizer for `file://` URIs (`file:///C:/foo` == `file:///c:/foo`).
pub fn canonical_uri_str_key(raw: &str) -> String {
    canonicalize_file_url_str(raw)
}

/// Produces a stable key for workspace root comparison using `sage_core::win32_path`.
pub fn workspace_root_key(root: &Path) -> String {
    let simplified = sage_core::win32_path::simplified(root);
    let authority = sage_core::win32_path::authority_path_key(&simplified);
    let text = authority.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && let Some((drive, tail)) = split_drive(rest)
        {
            return format!(r"\\?\{}:{}", drive.to_ascii_lowercase(), tail);
        }
        text.into_owned()
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}

fn canonicalize_file_url_str(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    if parsed.scheme() != "file" {
        return raw.to_owned();
    }
    if parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("localhost"))
    {
        let _ = parsed.set_host(None);
    }
    let text = parsed.as_str();
    if let Some(rest) = text.strip_prefix("file:///") {
        let mut normalized = normalize_percent_encoded_path(rest);
        let bytes = normalized.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = char::from(bytes[0].to_ascii_lowercase());
            normalized = format!("{drive}:{}", &normalized[2..]);
        }
        return format!("file:///{normalized}");
    }
    if let Some(rest) = text.strip_prefix("file://")
        && let Some((host, path)) = rest.split_once('/')
    {
        return format!("file://{host}/{}", normalize_percent_encoded_path(path));
    }
    text.to_owned()
}

fn strip_verbatim_unc_for_url(path: &Path) -> std::borrow::Cow<'_, Path> {
    if let Some(text) = path.to_str()
        && text
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        return std::borrow::Cow::Owned(PathBuf::from(format!(r"\\{}", &text[8..])));
    }
    std::borrow::Cow::Borrowed(path)
}

fn is_within_allowed_roots(path: &Path, allowed_roots: &[&Path]) -> bool {
    let Some(norm_path) = lexical_normalize(&sage_core::win32_path::simplified(path)) else {
        return false;
    };
    allowed_roots.iter().any(|root| {
        let simplified_root = sage_core::win32_path::simplified(root);
        if is_device_path(&simplified_root) {
            return false;
        }
        let Some(norm_root) = lexical_normalize(&simplified_root) else {
            return false;
        };
        normalized_path_starts_with(&norm_path, &norm_root)
    })
}

fn lexical_normalize(path: &Path) -> Option<PathBuf> {
    let mut parts: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                } else {
                    return None;
                }
            }
            other => parts.push(other),
        }
    }
    let mut out = PathBuf::new();
    for part in parts {
        out.push(part.as_os_str());
    }
    Some(out)
}

fn normalized_path_starts_with(path: &Path, root: &Path) -> bool {
    #[cfg(not(windows))]
    {
        let p_unc = path.to_string_lossy().starts_with("//");
        let r_unc = root.to_string_lossy().starts_with("//");
        if p_unc != r_unc {
            return false;
        }
    }
    let mut pc = path.components();
    for rc in root.components() {
        let Some(p_next) = pc.next() else {
            return false;
        };
        match (p_next, rc) {
            (Component::Prefix(pa), Component::Prefix(pb)) => {
                if !prefixes_match(pa.kind(), pb.kind()) {
                    return false;
                }
            }
            (a, b) if a == b => {}
            _ => return false,
        }
    }
    true
}

fn prefixes_match(a: Prefix<'_>, b: Prefix<'_>) -> bool {
    match (a, b) {
        (
            Prefix::UNC(s1, sh1) | Prefix::VerbatimUNC(s1, sh1),
            Prefix::UNC(s2, sh2) | Prefix::VerbatimUNC(s2, sh2),
        ) => s1.eq_ignore_ascii_case(s2) && sh1.eq_ignore_ascii_case(sh2),
        (
            Prefix::Disk(d1) | Prefix::VerbatimDisk(d1),
            Prefix::Disk(d2) | Prefix::VerbatimDisk(d2),
        ) => d1.eq_ignore_ascii_case(&d2),
        _ => a == b,
    }
}

fn normalize_percent_encoded_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = String::with_capacity(path.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            let decoded = (hi << 4) | lo;
            if is_safe_unreserved_path_byte(decoded) {
                out.push(char::from(decoded));
            } else {
                out.push('%');
                out.push(char::from(bytes[i + 1].to_ascii_uppercase()));
                out.push(char::from(bytes[i + 2].to_ascii_uppercase()));
            }
            i += 3;
            continue;
        }
        let ch = path[i..].chars().next().expect("valid utf8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_safe_unreserved_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'.'
                | b'_'
                | b'~'
                | b'@'
                | b'+'
                | b'('
                | b')'
                | b'!'
                | b','
                | b'$'
                | b'&'
                | b'\''
                | b'*'
                | b'='
                | b';'
                | b':'
        )
}

fn normalize_windows_drive_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str()
            && let Some((drive, tail)) = split_drive(text)
            && drive.is_ascii_lowercase()
        {
            return PathBuf::from(format!("{}:{}", drive.to_ascii_uppercase(), tail));
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn split_drive(text: &str) -> Option<(char, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some((char::from(bytes[0]), &text[2..]))
    } else {
        None
    }
}
