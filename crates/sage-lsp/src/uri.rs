use std::path::{Path, PathBuf};

use lsp_types::Uri;
use url::Url;

use crate::error::{LspError, Result};

/// Converts a filesystem path into a canonical `lsp_types::Uri`, normalizing
/// Windows verbatim prefixes and lowercasing the Windows drive letter (`file:///c:/...`)
/// so server and client URIs match without duplicate diagnostics (`#1807`).
pub fn path_to_uri(path: &Path) -> Result<Uri> {
    let simplified = sage_core::win32_path::simplified(path);
    let url =
        Url::from_file_path(&simplified).map_err(|()| LspError::InvalidPath(path.to_path_buf()))?;
    let canonical = canonicalize_file_url_str(url.as_str());
    canonical
        .parse::<Uri>()
        .map_err(|err| LspError::InvalidUri(format!("{canonical}: {err}")))
}

/// Converts an `lsp_types::Uri` back into a local filesystem `PathBuf`, normalizing
/// Windows drive letters to uppercase (`C:\...`) and simplifying verbatim prefixes.
pub fn uri_to_path(uri: &Uri) -> Result<PathBuf> {
    let normalized = canonicalize_file_url_str(uri.as_str());
    let parsed = Url::parse(&normalized)
        .map_err(|err| LspError::InvalidUri(format!("{normalized}: {err}")))?;
    if parsed.scheme() != "file" {
        return Err(LspError::InvalidUri(format!(
            "unsupported non-file URI scheme: {}",
            parsed.scheme()
        )));
    }
    let raw = parsed
        .to_file_path()
        .map_err(|()| LspError::InvalidUri(normalized.clone()))?;
    Ok(normalize_windows_drive_path(
        &sage_core::win32_path::simplified(&raw),
    ))
}

/// Normalizes an `lsp_types::Uri` into its canonical form (`file:///c:/...` on Windows).
pub fn normalize_uri(uri: &Uri) -> Result<Uri> {
    let canonical = canonical_uri_key(uri);
    canonical
        .parse::<Uri>()
        .map_err(|err| LspError::InvalidUri(format!("{canonical}: {err}")))
}

/// Returns a stable comparison key for `uri`, canonicalizing scheme, `localhost`
/// host, Windows drive-letter casing, and percent-encoded drive colons (`%3A`).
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
    let Some(rest) = text.strip_prefix("file:///") else {
        return text.to_owned();
    };
    let bytes = rest.as_bytes();
    if !bytes.is_empty() && bytes[0].is_ascii_alphabetic() {
        if bytes.get(1) == Some(&b':') {
            let drive = char::from(bytes[0].to_ascii_lowercase());
            return format!("file:///{drive}:{}", &rest[2..]);
        }
        if bytes.len() >= 4
            && bytes[1] == b'%'
            && bytes[2] == b'3'
            && matches!(bytes[3], b'a' | b'A')
        {
            let drive = char::from(bytes[0].to_ascii_lowercase());
            return format!("file:///{drive}:{}", &rest[4..]);
        }
    }
    text.to_owned()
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
