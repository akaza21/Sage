use super::*;

#[test]
fn unwraps_anthropic_401_and_429_json_without_raw_json_headline() {
    let auth = format_provider_error(
        r#"API Error: 401 {"type":"error","error":{"type":"authentication_error","message":"Invalid API key"}}"#,
    );
    assert_eq!(auth.category, ErrorCategory::AuthRequired);
    assert_eq!(auth.reason, TurnTerminalReason::AuthRequired);
    assert!(!auth.headline.contains('{'));
    assert!(auth.headline.contains("Invalid API key"));
    assert!(auth.remediation.is_some());

    let rate = format_provider_error(
        r#"429 {"type":"error","error":{"type":"rate_limit_error","message":"Rate limit exceeded for requests"}}"#,
    );
    assert_eq!(rate.category, ErrorCategory::RateLimit);
    assert_eq!(rate.reason, TurnTerminalReason::Other);
    assert!(!rate.headline.contains('{'));
    assert!(rate.headline.contains("Rate limit exceeded"));
    assert!(rate.remediation.is_some());
}

#[test]
fn handles_truncated_json_and_pi_auth_wording() {
    let broken = format_provider_error(r#"529 {"type":"error","error":{"type":"overloaded_error""#);
    assert_eq!(broken.category, ErrorCategory::Overloaded);
    assert!(!broken.headline.contains('{'));
    assert_eq!(broken.headline, "Provider overloaded (HTTP 529).");

    let pi = format_provider_error("No API key found for anthropic. Use /login.");
    assert_eq!(pi.category, ErrorCategory::AuthRequired);
    assert_eq!(pi.reason, TurnTerminalReason::AuthRequired);
}
