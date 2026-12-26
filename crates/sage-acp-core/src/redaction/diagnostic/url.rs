use super::super::text::{
    credentials::{contains_token, has_userinfo, public_token_key, sensitive_key, url_userinfo},
    paths::{PathMode, absolute_path},
    secrets::REDACTED,
    tokens::url_path_secret_span,
};

/// Sanitizes an `http://` or `https://` URL token in `PathMode::Diagnostic`,
/// preserving any trailing `]` that belongs to an already-emitted `[redacted]`
/// sentinel so repeated sanitization stays strictly idempotent.
pub(super) fn sanitize_http_url_token<'a>(
    token: &'a str,
    prefix: &str,
    bare: &'a str,
    suffix: &'a str,
) -> Option<(String, &'a str)> {
    let (candidate, remaining_suffix) = if bare.ends_with("[redacted") && suffix.starts_with(']') {
        (
            &token[prefix.len()..prefix.len() + bare.len() + 1],
            &suffix[1..],
        )
    } else {
        (bare, suffix)
    };
    sanitize_http_url(candidate).map(|sanitized| (sanitized, remaining_suffix))
}

/// Sanitizes an `http://` or `https://` URL in `PathMode::Diagnostic`:
/// - redacts `user:pass@` userinfo,
/// - redacts path-embedded webhook/bot credentials (`url_path_secret_span`),
/// - redacts query parameter values (rather than blanking the entire URL)
///   while preserving the public scheme, host, and safe path.
fn sanitize_http_url(bare: &str) -> Option<String> {
    let has_scheme = |scheme: &str| {
        bare.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    if !has_scheme("http://") && !has_scheme("https://") {
        return None;
    }
    let mut url = bare.to_owned();
    let mut modified = false;

    if let Some((start, end)) = url_userinfo(&url) {
        if has_userinfo(&url[end..])
            || absolute_path(&url[end + 1..], PathMode::Diagnostic).is_some()
        {
            return Some(REDACTED.to_owned());
        }
        url.replace_range(start..end, REDACTED);
        modified = true;
    }

    if let Some((start, end)) = url_path_secret_span(&url) {
        url.replace_range(start..end, REDACTED);
        modified = true;
    }

    let (before_fragment, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
    let (base, query) = match before_fragment.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (before_fragment, None),
    };

    // Fail closed if the scheme/host/path still embeds a secret token (e.g.
    // `ghp_...` or JWT in path) even when a query string is present.
    if contains_token(base) {
        return Some(REDACTED.to_owned());
    }

    let is_secret_value = |key: &str, value: &str| {
        !value.is_empty()
            && value != REDACTED
            && (!public_token_key(key)
                || sensitive_key(key)
                || contains_token(value)
                || absolute_path(value, PathMode::Diagnostic).is_some())
    };
    let mut shown = base.to_owned();
    for (index, pair) in query
        .into_iter()
        .flat_map(|query| query.split('&'))
        .enumerate()
    {
        shown.push(if index == 0 { '?' } else { '&' });
        match pair.split_once('=') {
            Some((key, value)) if is_secret_value(key, value) => {
                shown.extend([key, "=", REDACTED]);
            }
            None if pair != REDACTED && contains_token(pair) => shown.push_str(REDACTED),
            _ => shown.push_str(pair),
        }
    }
    if fragment != "#[redacted]" && contains_token(fragment) {
        shown.push_str("#[redacted]");
        modified = true;
    } else {
        shown.push_str(fragment);
    }
    (modified || query.is_some()).then_some(shown)
}
