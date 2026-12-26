use super::*;

const JWT: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";

#[test]
fn the_contract_query_keys_are_redacted_whatever_their_value() {
    for key in [
        "refresh_token",
        "client_secret",
        "client_assertion",
        "apikey",
        "api-key",
        "X-Amz-Signature",
        "x-amz-credential",
        "X-Amz-Security-Token",
        "X-Goog-Signature",
        "state",
    ] {
        let redacted = redact_url(&format!("https://example.com/cb?{key}=short&page=2"));
        assert_eq!(
            redacted,
            format!("https://example.com/cb?{key}=[redacted]&page=2"),
            "{key}"
        );
    }
}

#[test]
fn random_tokens_are_redacted_and_ordinary_words_survive_in_every_place() {
    let places = |value: &str| {
        [
            format!("https://example.com/posts/{value}"),
            format!("https://example.com/?next={value}&q=boats"),
            format!("https://example.com/?{value}"),
            format!("https://example.com/#{value}"),
        ]
    };
    for slug in [
        "Rust2024-Edition-Release-Notes",
        "covid19-vaccine-Update-2021-Moderna",
        "how_to_configure_the_reverse_proxy_server",
        "how-to-build-a-lighthouse-in-ten-days-2024",
        "iPhone15ProMaxReview2024Edition",
        "507f1f77bcf86cd799439011",
        "123E4567-E89B-12D3-A456-426614174000",
    ] {
        for url in places(slug) {
            assert_eq!(redact_url(&url), url);
        }
    }
    let hex = "0123456789abcdef".repeat(2);
    for token in [
        JWT,
        hex.as_str(),
        "ghp_abcdefghijklmnopqrstu",
        "Xk9_fQ2-mZ7pL4wR8tY1uV6s",
        "Ab3dEf6hIj9kLm2nOp5qRs8t",
        "QWxhZGRpbjpvcGVuIHNlc2FtZQQWxhZGRpbjpvcGVu",
    ] {
        assert_eq!(
            places(token).map(|url| redact_url(&url)),
            [
                "https://example.com/posts/%5Bredacted%5D",
                "https://example.com/?next=[redacted]&q=boats",
                "https://example.com/?[redacted]",
                "https://example.com/#[redacted]",
            ],
            "{token}"
        );
    }
}

#[test]
fn credential_path_segments_are_redacted_but_git_object_ids_are_kept() {
    assert_eq!(
        redact_url(&format!("https://example.com/reset/{JWT}/done")),
        "https://example.com/reset/%5Bredacted%5D/done"
    );
    let sha1 = "0123456789abcdef0123456789abcdef01234567";
    let sha256 = "0123456789abcdef".repeat(4);
    for hash in [sha1, sha256.as_str()] {
        let url = format!("https://forge.example/acme/sage/commit/{hash}");
        assert_eq!(redact_url(&url), url);
    }
    let other = "0123456789abcdef".repeat(3);
    assert_eq!(
        redact_url(&format!("https://example.com/files/{other}")),
        "https://example.com/files/%5Bredacted%5D"
    );
    assert_eq!(
        redact_url("https://example.com/k/%41b3dEf6hIj9kLm2nOp5qRs8t"),
        "https://example.com/k/%5Bredacted%5D"
    );
}

#[test]
fn redact_url_is_idempotent() {
    for input in [
        format!("https://user:pass@example.com/reset/{JWT}?token=a&next={JWT}#state=x&{JWT}"),
        "https://example.com/a/Ab3dEf6hIj9kLm2nOp5qRs8t/b?client_secret=s;page=1".into(),
        "https://example.com/wiki/Lighthouse?q=red#History".into(),
        "https://example.com/%5Bredacted%5D?[redacted]&x=[redacted]".into(),
        "not a url".into(),
        "ftp://example.com/file".into(),
    ] {
        let once = redact_url(&input);
        assert_eq!(redact_url(&once), once, "{input}");
        assert!(!once.contains("eyJ"), "{once}");
    }
}

#[test]
fn quoted_page_text_with_an_address_keeps_its_closing_quote() {
    for text in [
        "https://example.com/",
        "see \"https://example.com/a\" there",
        "C:\\",
    ] {
        let quoted = serde_json::to_string(text).unwrap();
        assert_eq!(redact_console(&quoted), quoted);
    }
    assert_eq!(
        redact_console(r#""https://example.com/?token=abc""#),
        r#""https://example.com/?token=[redacted]""#
    );
}

#[test]
fn page_text_filter_removes_controls_and_bounds_multibyte_text() {
    assert_eq!(safe_page_text("A\u{202e}B\nC", 16, true), "AB\nC");
    assert_eq!(safe_page_text("A\u{2066}B\nC\t", 16, false), "ABC");
    assert_eq!(safe_page_text("ééé", 5, true), "éé");
}

#[test]
fn raw_cdp_results_redact_secret_fields_and_token_strings_but_stay_json() {
    let mut result = BrowserResult::Cdp {
        result: serde_json::json!({
            "result": {"type": "string", "value": format!("Bearer {JWT}")},
            "headers": {"authorization": "Basic abc", "accept": "text/html"},
            "nested": [{"password": "hunter2"}, "https://x.example/cb?code=abc&page=2"],
            "count": 3
        }),
    };
    redact_result(&mut result);
    let BrowserResult::Cdp { result } = result else {
        unreachable!()
    };
    let text = result.to_string();
    assert!(!text.contains(JWT) && !text.contains("hunter2") && !text.contains("Basic abc"));
    assert_eq!(result["headers"]["accept"], "text/html");
    assert_eq!(
        result["nested"][1],
        "https://x.example/cb?code=[redacted]&page=2"
    );
    assert_eq!(result["count"], 3);
}
