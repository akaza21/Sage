use super::sanitize_diagnostic_text;

#[path = "canaries.rs"]
mod canaries;

fn assert_redacted(input: &str, expected: &str) {
    let actual = sanitize_diagnostic_text(input);
    assert_eq!(actual, expected, "{input:?}");
    assert_eq!(
        sanitize_diagnostic_text(&actual),
        actual,
        "idempotent: {input:?}"
    );
}

#[test]
fn secrets_and_paths_are_replaced_in_place_and_public_text_stays() {
    for (input, expected) in [
        ("Bearer\r\rprivate-token", "Bearer\r\r[redacted]"),
        (
            "Authorization: Digest username=\"private multi word\" denied",
            "Authorization: [redacted] [redacted] denied",
        ),
        (
            "aUtHoRiZaTiOn:  bAsIc  private-token",
            "aUtHoRiZaTiOn:  [redacted]  [redacted]",
        ),
        ("Authorization:Basic dXNlcjpwYXNz", "[redacted] [redacted]"),
        ("Authorization=Basic private-token", "[redacted] [redacted]"),
        ("Bearer:'private multi word' denied", "[redacted] denied"),
        (
            "Bearer \"private multi word\" denied",
            "Bearer [redacted] denied",
        ),
        (
            "Authorization: \"Bearer private token\" denied",
            "Authorization: [redacted] denied",
        ),
        ("--token=' private multi word' denied", "[redacted] denied"),
        (
            "KEY=  \"private multi word\" denied",
            "[redacted]  [redacted] denied",
        ),
        (
            r#"--secret "private \"multi\" word" denied"#,
            "--secret [redacted] denied",
        ),
        (
            "--password 'private\r\nmulti word' denied",
            "--password [redacted] denied",
        ),
        (
            r#""failed Bearer private-token""#,
            r#""failed Bearer [redacted]""#,
        ),
        (
            r#""failed --token private-token""#,
            r#""failed --token [redacted]""#,
        ),
        (
            r#""Authorization: private-token""#,
            r#""Authorization: [redacted]""#,
        ),
        (
            r#""message": "Incorrect API key provided: sk-abc. You can find help.""#,
            r#""message": "Incorrect API key provided: [redacted]. You can find help.""#,
        ),
        (
            r#""/home/u/x: permission denied; retry later""#,
            r#""[path]: permission denied; retry later""#,
        ),
        (
            r#""File /home/u/x\" Retry later"#,
            r#""File [path]\" Retry later"#,
        ),
        (r"'C:\' Retry later", "'[path]' Retry later"),
        (
            r#""KEY='private multi word' denied""#,
            r#""[redacted] denied""#,
        ),
        (
            r#"Bearer "private-token retry later"#,
            "Bearer [redacted] retry later",
        ),
        (
            r#""headers":{"Authorization":"Bearer abc"}"#,
            r#""headers":{"Authorization":[redacted]}"#,
        ),
        (
            r#"{"token":"abc","user":"bob","password":"xyz","count":3}"#,
            r#"{"token":[redacted],"user":"bob","password":[redacted],"count":3}"#,
        ),
        (
            r#"{"credentials":{"user":"canary-user","password":"canary-password"},"count":3}"#,
            r#"{"credentials":[redacted],"count":3}"#,
        ),
        (
            r#"{"tokens":3,"credentials":["canary-one","canary-two"],"count":4}"#,
            r#"{"tokens":3,"credentials":[redacted],"count":4}"#,
        ),
        (
            r#"{"path":"C:\\private\\file","token":"canary-token"}"#,
            r#"{"path":"[path]","token":[redacted]}"#,
        ),
        (
            r#"{"token":"abc","url":"https://user:secret@host/"}"#,
            r#"{"token":[redacted],"url":"https://[redacted]@host/"}"#,
        ),
        (r#"{"to\u006ben":"canary"}"#, r#"{"to\u006ben":[redacted]}"#),
        (
            r#"{\"token\":\"prefix\\\"tail-canary\"}"#,
            r#"{\"token\":[redacted]}"#,
        ),
        (r"C:\Users\John Paul Smith\.ssh\id failed", "[path] failed"),
        (
            "Proxy-Authorization: Basic abc",
            "Proxy-Authorization: [redacted] [redacted]",
        ),
        ("--refresh-token abc", "--refresh-token [redacted]"),
        ("Cookie: abc", "Cookie: [redacted]"),
        (
            "--password 'it's secret' denied",
            "--password [redacted] denied",
        ),
        (
            "--password 'it's secret never closed",
            "--password [redacted]",
        ),
        (
            r"Cannot open C:\a\b because C:\c is locked",
            "Cannot open [path] because [path] is locked",
        ),
        (r"C:\Users\John Smith failed", "[path] failed"),
        ("spring.datasource.password=hunter2", "[redacted]"),
        ("key[0]=abc", "[redacted]"),
        ("KEY = \"private multi word\"", "KEY = [redacted]"),
        (
            "Authorization :  private-token",
            "Authorization :  [redacted]",
        ),
        ("password: hunter2", "password: [redacted]"),
        ("--token:abc", "[redacted]"),
        ("curl -d @/home/u/secret", "curl -d [path]"),
        ("config:/home/u/x", "[path]"),
        (
            r#"error: expected "KEY=" but got "x""#,
            r#"error: expected "KEY=" but got "x""#,
        ),
        (r#"Bearer ""secret"#, "Bearer [redacted]"),
        (r#"KEY="a"rest"#, "[redacted]"),
        ("--client-secret : abc", "--client-secret : [redacted]"),
        (r#""password"="abc""#, "[redacted]"),
        (
            r#""[{\"token\":\"canary\"}]""#,
            r#""[{\"token\":[redacted]}]""#,
        ),
        (
            r#"{\"message\":\"--token canary\"}"#,
            r#"{\"message\":\"--token [redacted]\"}"#,
        ),
        (
            r#"{"files":{"/home/alice/project/config.toml":"permission denied"}}"#,
            r#"{"files":{"[path]":"permission denied"}}"#,
        ),
        (
            r#"{"user":"bob","token" : "canary"}"#,
            r#"{"user":"bob","token" : [redacted]}"#,
        ),
        (
            r#"{"token":"abc","url":"https:\/\/alice:canary@host\/"}"#,
            r#"{"token":[redacted],"url":"https://[redacted]@host/"}"#,
        ),
        (
            r#"{"token":"abc","message":"https://user:secret@host/ failed"}"#,
            r#"{"token":[redacted],"message":"https://[redacted]@host/ failed"}"#,
        ),
    ] {
        assert_redacted(input, expected);
    }
}

#[test]
fn over_budget_values_and_paths_fail_closed_with_a_marker() {
    for (input, expected) in [
        (
            format!("KEY=\"alpha beta {}\" denied", "x".repeat(1100)),
            "[redacted]",
        ),
        (
            format!("KEY=\"{}\" denied", "\u{754c}".repeat(400)),
            "[redacted]",
        ),
        (
            format!("KEY=\"a\"{} denied", "rest".repeat(300)),
            "[redacted]",
        ),
        (
            format!(r"C:\Users\John{}Smith\.ssh\id", " ".repeat(2048)),
            "[path]",
        ),
        ("--password 'private ".repeat(4096), "--password [redacted]"),
    ] {
        assert_eq!(sanitize_diagnostic_text(&input), expected);
    }
}

#[test]
fn many_compact_credentials_keep_public_fields() {
    let input = format!(
        "[{}]",
        [r#"{"user":"bob","token":"canary"}"#; 4096].join(",")
    );
    let expected = format!(
        "[{}]",
        [r#"{"user":"bob","token":[redacted]}"#; 4096].join(",")
    );
    assert_redacted(&input, &expected);
}
