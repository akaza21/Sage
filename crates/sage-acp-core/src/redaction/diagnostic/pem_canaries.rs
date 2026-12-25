use super::sanitize_diagnostic_text;

#[test]
fn private_keys_are_hidden_and_keep_the_text_after_only_a_matching_bounded_end() {
    let long_label = format!("{} PRIVATE KEY", "\u{754c}".repeat(400));
    for (label, readable_label) in [
        ("PRIVATE KEY", true),
        ("RSA PRIVATE KEY", true),
        ("OPENSSH PRIVATE KEY", true),
        ("EC PRIVATE KEY", true),
        ("ENCRYPTED PRIVATE KEY", true),
        (long_label.as_str(), false),
    ] {
        let begin = format!("-----BEGIN {label}-----\npem-body-canary\n");
        let end = format!("-----END {label}-----");
        for (body, closed) in [
            (format!("{begin}{end}"), true),
            (format!("{begin}{end}\n{begin}{end}"), true),
            (format!("{begin}-----END OTHER PRIVATE KEY-----"), false),
            (format!("{begin}{}{end}", "x".repeat(2048)), false),
            (begin, false),
        ] {
            let actual = sanitize_diagnostic_text(&format!("before {body} after"));
            assert!(actual.starts_with("before [redacted]"), "{actual:?}");
            assert!(!actual.contains("pem-body-canary"), "{actual:?}");
            assert_eq!(
                actual.ends_with(" after"),
                closed && readable_label,
                "{label}: {actual:?}"
            );
            assert_eq!(sanitize_diagnostic_text(&actual), actual);
        }
    }
}

#[test]
fn a_private_key_attached_to_other_text_hides_its_body() {
    for prefix in ["\"", "pem:", "key=", "(", "prefix"] {
        for footer in ["-----END RSA PRIVATE KEY----- after", ""] {
            let input = format!(
                "before {prefix}-----BEGIN RSA PRIVATE KEY-----\npem-body-canary\n{footer}"
            );
            let actual = sanitize_diagnostic_text(&input);
            assert!(!actual.contains("pem-body-canary"), "{actual:?}");
            assert!(actual.contains("[redacted]"), "{actual:?}");
            assert_eq!(sanitize_diagnostic_text(&actual), actual);
        }
    }
}
