//! Prompt and SQLite-persistence URL sanitization helpers.

use url::Url;

/// Clears userinfo and strips sensitive query parameters in place while preserving remaining
/// query encoding verbatim (shared by `sanitize_url_for_prompt` and `sanitize_history_url`).
pub(in crate::browser) fn strip_sensitive_query(parsed: &mut Url) {
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    let Some(raw_q) = parsed.query().map(str::to_owned) else {
        return;
    };
    let mut stripped = false;
    let kept: Vec<&str> = raw_q
        .split('&')
        .filter(|seg| {
            let raw_key = seg.split('=').next().unwrap_or("");
            let decoded = url::form_urlencoded::parse(raw_key.as_bytes())
                .next()
                .map(|(k, _)| k.into_owned())
                .unwrap_or_else(|| raw_key.to_owned());
            if is_sensitive_param_key(&decoded) {
                stripped = true;
                false
            } else {
                true
            }
        })
        .collect();
    if stripped {
        let joined = kept.join("&");
        parsed.set_query((!joined.is_empty()).then_some(joined.as_str()));
    }
}

/// Strips userinfo and sensitive query/fragment parameters (`token`, `key`, `secret`, `auth`,
/// `code`, passwords, sessions, signatures) before interpolating a browser URL into agent prompts.
pub fn sanitize_url_for_prompt(raw: &str) -> String {
    let trimmed = raw.trim();
    let Ok(mut parsed) = Url::parse(trimmed) else {
        return trimmed
            .split(['?', '#'])
            .next()
            .unwrap_or(trimmed)
            .to_owned();
    };
    strip_sensitive_query(&mut parsed);
    if let Some(frag) = parsed.fragment()
        && fragment_has_sensitive_param(frag)
    {
        parsed.set_fragment(None);
    }
    parsed.to_string()
}

/// Strips fragment (`#...`), userinfo, and sensitive query parameters, and caps byte length
/// before persisting a browser tab URL to SQLite (`W9`/`P2-7`).
pub fn sanitize_url_for_persistence(raw: &str, max_bytes: usize) -> String {
    let cleaned = sanitize_url_for_prompt(raw);
    let no_frag = cleaned.split('#').next().unwrap_or(&cleaned);
    let mut end = max_bytes.min(no_frag.len());
    while !no_frag.is_char_boundary(end) {
        end -= 1;
    }
    no_frag[..end].to_owned()
}

const BENIGN_PARAM_KEYS: &[&str] = &[
    "country_code",
    "language_code",
    "currency_code",
    "postal_code",
    "zip_code",
    "sort_key",
];

const EXACT_SENSITIVE_PARAM_KEYS: &[&str] = &["state", "nonce"];

const SEGMENT_SENSITIVE_PARAM_KEYS: &[&str] = &[
    "code",
    "key",
    "token",
    "apikey",
    "secret",
    "auth",
    "authorization",
    "password",
    "passwd",
    "pwd",
    "jwt",
    "session",
    "sid",
    "sig",
    "signature",
    "credential",
    "credentials",
    "bearer",
    "cookie",
    "oauth",
    "ticket",
];

fn is_sensitive_param_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() || BENIGN_PARAM_KEYS.contains(&lower.as_str()) {
        return false;
    }
    EXACT_SENSITIVE_PARAM_KEYS.contains(&lower.as_str())
        || SEGMENT_SENSITIVE_PARAM_KEYS.contains(&lower.as_str())
        || lower
            .split(['_', '-', '.', '[', ']'])
            .any(|seg| SEGMENT_SENSITIVE_PARAM_KEYS.contains(&seg))
        || ["token", "secret", "password", "sessionid", "apikey"]
            .iter()
            .any(|needle| lower.contains(needle))
}

fn fragment_has_sensitive_param(fragment: &str) -> bool {
    let trimmed = fragment.trim_start_matches('?');
    trimmed.split('&').any(|part| {
        part.split_once('=')
            .is_some_and(|(k, _)| is_sensitive_param_key(k))
    })
}
