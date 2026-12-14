//! Text-pattern classifiers for OAuth refresh failures, auth/rate-limit errors, and exit codes.

/// Normalized auth-expiry detail derived from the turn's typed harness metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthExpired {
    pub harness_display_name: Option<String>,
    pub provider: Option<String>,
}

pub(super) fn contains_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| lower.contains(n))
}

pub(super) fn is_cancelled_message(lower: &str) -> bool {
    lower.contains("cancelled") || lower.contains("canceled")
}

pub(super) fn detect_oauth_refresh_error(
    raw: Option<&str>,
    lower: &str,
    harness_display_name: Option<&str>,
) -> Option<AuthExpired> {
    let is_refresh = contains_any(
        lower,
        &[
            "oauth refresh failed",
            "token refresh failed",
            "refreshanthropictoken",
            "refreshopenaitoken",
            "refreshgoogletoken",
        ],
    ) || (has_node_stack_trace(lower)
        && contains_any(
            lower,
            &["oauth", "refresh", "authstorage", "credentials", "token"],
        ));
    if !is_refresh {
        return None;
    }
    Some(AuthExpired {
        harness_display_name: harness_display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        provider: extract_oauth_provider(raw.unwrap_or(""), lower),
    })
}

pub(super) fn has_node_stack_trace(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "at process.processticksandrejections",
            "node:internal/",
            "\n    at ",
            " at async ",
        ],
    )
}

const KNOWN_PROVIDERS: &[(&str, &str)] = &[
    ("anthropic", "Anthropic"),
    ("openai", "OpenAI"),
    ("gemini", "Gemini"),
    ("google", "Google"),
    ("copilot", "Copilot"),
    ("github", "GitHub"),
    ("openrouter", "OpenRouter"),
    ("xai", "xAI"),
];

fn extract_oauth_provider(raw: &str, lower: &str) -> Option<String> {
    if let Some(after) = lower.split("oauth refresh failed for ").nth(1) {
        let tok: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_'))
            .collect();
        if !tok.is_empty() {
            return Some(format_provider_name(&tok));
        }
    }
    if let Some(idx) = lower.find("refresh")
        && let Some(end) = raw[idx + 7..].to_ascii_lowercase().find("token")
    {
        let cand = raw[idx + 7..idx + 7 + end].trim();
        if !cand.is_empty() && cand.len() <= 24 && cand.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some(format_provider_name(cand));
        }
    }
    KNOWN_PROVIDERS
        .iter()
        .find(|(needle, _)| lower.contains(needle))
        .map(|(_, display)| (*display).to_owned())
}

fn format_provider_name(raw: &str) -> String {
    KNOWN_PROVIDERS
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(raw))
        .map_or_else(|| sentence_case(raw), |(_, v)| (*v).to_owned())
}

pub(super) fn is_auth_error(lower: &str) -> bool {
    const AUTH_KW: &[&str] = &[
        "required",
        "failed",
        "expired",
        "invalid",
        "unauthenticated",
    ];
    const PHRASES: &[&str] = &[
        "sign in",
        "sign-in",
        "not logged in",
        "login required",
        "please log in",
        "token expired",
        "expired token",
        "invalid api key",
        "unauthorized",
        "http 401",
        "status 401",
        "401 ",
    ];
    (lower.contains("auth") && contains_any(lower, AUTH_KW))
        || (lower.contains("api key") && lower.contains("missing"))
        || contains_any(lower, PHRASES)
        || lower.ends_with(" 401")
}

pub(super) fn is_rate_limit_error(lower: &str) -> bool {
    const PHRASES: &[&str] = &[
        "rate limit",
        "rate-limit",
        "ratelimit",
        "usage limit",
        "quota",
        "too many requests",
        "429",
    ];
    contains_any(lower, PHRASES) || (lower.contains("capacity") && lower.contains("limit"))
}

pub(super) fn extract_exit_code(lower: &str) -> Option<i32> {
    let after = lower
        .split("with code ")
        .nth(1)
        .or_else(|| lower.split("exit code ").nth(1))?;
    let token = after
        .split(|c: char| !c.is_ascii_digit() && c != '-')
        .next()?;
    token.parse::<i32>().ok()
}

pub(super) fn concise_human_summary(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.chars().count() > 140
        || trimmed.contains('{')
        || lower.contains("stack backtrace")
        || lower.contains("panicked at")
        || has_node_stack_trace(&lower)
    {
        return None;
    }
    Some(sentence_case(trimmed))
}

pub(super) fn sentence_case(text: &str) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(trimmed.len());
    out.extend(first.to_uppercase());
    out.push_str(chars.as_str());
    out
}
