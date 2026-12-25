use std::path::Path;

use super::LexicalPath;
use crate::redaction::text::credentials::{contains_token, has_userinfo};

/// Whether a word names a UNC path, an absolute path with `..` traversal, or an outside
/// absolute path containing a sensitive segment (`.env`, `.ssh`, `secret`, etc.).
pub(super) fn is_forbidden_path_word(raw: &str, workspace_roots: &[&Path]) -> bool {
    let candidate = raw
        .split_once('=')
        .map_or(raw, |(_, v)| v)
        .trim_matches(['"', '\'', '`', '(', ')', ';', ',', '|', '&']);
    if candidate.is_empty() {
        return false;
    }
    if candidate.starts_with(r"\\") && !candidate.starts_with(r"\\?\") {
        return true;
    }
    let lower = candidate.to_ascii_lowercase();
    if lower.starts_with("file:") {
        return true;
    }
    if let Some((prefix, rest)) = candidate.split_once(':')
        && prefix.len() > 1
        && rest.starts_with('/')
        && !matches!(prefix.to_ascii_lowercase().as_str(), "http" | "https")
    {
        return true;
    }
    let is_drive_abs = candidate.len() >= 3
        && candidate.as_bytes()[0].is_ascii_alphabetic()
        && candidate.as_bytes()[1] == b':'
        && matches!(candidate.as_bytes()[2], b'\\' | b'/');
    let after_slashes = candidate.trim_start_matches('/');
    let is_posix_abs = candidate.starts_with('/')
        && (after_slashes.contains(['/', '\\'])
            || (candidate.starts_with("//") && is_sensitive_path_segment(after_slashes)));
    if !is_drive_abs && !is_posix_abs {
        return false;
    }
    if candidate.split(['\\', '/']).any(|seg| seg == "..") {
        return true;
    }
    !is_admitted_workspace_path(candidate, workspace_roots) && !is_safe_explicit_path(candidate)
}

pub(super) fn is_sensitive_path_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".ssh"
            | ".gnupg"
            | ".aws"
            | ".kube"
            | ".docker"
            | ".npmrc"
            | ".netrc"
            | ".pypirc"
            | ".git-credentials"
            | ".env"
            | "shadow"
            | "passwd"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
            | "ntds.dit"
            | "sam"
    ) || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with(".kdbx")
    {
        return true;
    }
    [
        "secret",
        "password",
        "credential",
        "private_key",
        "private-key",
        "apikey",
        "api_key",
        "api-key",
        "token",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub(super) fn has_sensitive_segment(parsed: &LexicalPath) -> bool {
    parsed
        .segments
        .iter()
        .any(|seg| is_sensitive_path_segment(seg))
}

pub(super) fn is_safe_explicit_path(candidate: &str) -> bool {
    if contains_token(candidate) || has_userinfo(candidate) {
        return false;
    }
    let Some(parsed) = LexicalPath::parse(candidate) else {
        return false;
    };
    !has_sensitive_segment(&parsed)
}

pub(super) fn is_admitted_workspace_path(candidate: &str, workspace_roots: &[&Path]) -> bool {
    if contains_token(candidate) || has_userinfo(candidate) {
        return false;
    }
    let Some(parsed) = LexicalPath::parse(candidate) else {
        return false;
    };
    workspace_roots.iter().any(|root| {
        root.to_str()
            .and_then(LexicalPath::parse)
            .is_some_and(|root_parsed| parsed.strip_strict_prefix(&root_parsed).is_some())
    })
}
