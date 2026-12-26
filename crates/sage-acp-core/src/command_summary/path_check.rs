use std::path::Path;

use super::LexicalPath;
use crate::redaction::text::{
    credentials::{contains_token, has_userinfo},
    paths::drive,
};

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
    if let Some((scheme, rest)) = candidate.split_once(':') {
        let is = |name: &str| scheme.eq_ignore_ascii_case(name);
        let is_web = is("http") || is("https");
        if is("file") || (scheme.len() > 1 && rest.starts_with('/') && !is_web) {
            return true;
        }
    }
    let is_drive_abs = drive(candidate.as_bytes()).is_some();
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
        || [".pem", ".key", ".p12", ".pfx", ".kdbx"]
            .iter()
            .any(|extension| lower.ends_with(extension))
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

pub(super) fn has_sensitive_segment(parsed: &LexicalPath<'_>) -> bool {
    parsed
        .segments
        .iter()
        .any(|seg| is_sensitive_path_segment(seg))
}

pub(super) fn is_safe_explicit_path(candidate: &str) -> bool {
    parse_without_credentials(candidate).is_some_and(|path| !has_sensitive_segment(&path))
}

pub(super) fn is_admitted_workspace_path(candidate: &str, workspace_roots: &[&Path]) -> bool {
    parse_without_credentials(candidate)
        .is_some_and(|path| path.below_any(workspace_roots).is_some())
}

fn parse_without_credentials(candidate: &str) -> Option<LexicalPath<'_>> {
    if contains_token(candidate) || has_userinfo(candidate) {
        return None;
    }
    LexicalPath::parse(candidate)
}
