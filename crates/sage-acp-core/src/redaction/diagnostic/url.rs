use super::super::text::{
    credentials::{contains_token, has_userinfo, public_token_key, sensitive_key, url_userinfo},
    paths::{PathMode, absolute_path},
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
    let lower = bare.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    let mut url = bare.to_owned();
    let mut modified = false;

    if let Some((start, end)) = url_userinfo(&url) {
        if has_userinfo(&url[end..])
            || absolute_path(&url[end + 1..], PathMode::Diagnostic).is_some()
        {
            return Some("[redacted]".to_owned());
        }
        url.replace_range(start..end, "[redacted]");
        modified = true;
    }

    if let Some((start, end)) = url_path_secret_span(&url) {
        url.replace_range(start..end, "[redacted]");
        modified = true;
    }

    let (before_fragment, fragment) = match url.find('#') {
        Some(idx) => (&url[..idx], Some(&url[idx..])),
        None => (url.as_str(), None),
    };
    let (base, query) = match before_fragment.find('?') {
        Some(idx) => (&before_fragment[..idx], Some(&before_fragment[idx + 1..])),
        None => (before_fragment, None),
    };

    // Fail closed if the scheme/host/path still embeds a secret token (e.g.
    // `ghp_...` or JWT in path) even when a query string is present.
    if contains_token(base) {
        return Some("[redacted]".to_owned());
    }

    if let Some(q) = query {
        let mut rebuilt = String::with_capacity(url.len());
        rebuilt.push_str(base);
        rebuilt.push('?');
        for (idx, pair) in q.split('&').enumerate() {
            if idx > 0 {
                rebuilt.push('&');
            }
            if let Some((key, val)) = pair.split_once('=') {
                rebuilt.push_str(key);
                rebuilt.push('=');
                if val.is_empty() || val == "[redacted]" {
                    rebuilt.push_str(val);
                } else if !public_token_key(key)
                    || sensitive_key(key)
                    || contains_token(val)
                    || absolute_path(val, PathMode::Diagnostic).is_some()
                {
                    rebuilt.push_str("[redacted]");
                    modified = true;
                } else {
                    rebuilt.push_str(val);
                }
            } else if pair == "[redacted]" {
                rebuilt.push_str(pair);
            } else if contains_token(pair) {
                rebuilt.push_str("[redacted]");
                modified = true;
            } else {
                rebuilt.push_str(pair);
            }
        }
        if let Some(frag) = fragment {
            if frag == "#[redacted]" {
                rebuilt.push_str(frag);
            } else if contains_token(frag) {
                rebuilt.push_str("#[redacted]");
                modified = true;
            } else {
                rebuilt.push_str(frag);
            }
        }
        return Some(if modified { rebuilt } else { url });
    }

    if let Some(frag) = fragment
        && frag != "#[redacted]"
        && contains_token(frag)
    {
        let mut rebuilt = base.to_owned();
        rebuilt.push_str("#[redacted]");
        return Some(rebuilt);
    }

    if modified { Some(url) } else { None }
}
