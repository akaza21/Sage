use super::*;

#[test]
fn diagnostics_never_contain_sensitive_input() {
    let canary = b"token=never-log-this";
    let mut ring = StderrRing::new(8, 4);
    ring.ingest(canary);
    let serialized = serde_json::to_string(&ring.safe_summary()).unwrap();
    assert!(!serialized.contains("never-log-this"));
    assert_eq!(ring.bytes.len(), 4);
    assert!(ring.safe_summary().truncated);
}

#[test]
fn stderr_diagnostic_extracts_a_redacted_json_rpc_error() {
    let mut ring = StderrRing::new(512, 512);
    ring.ingest(
        br#"{"jsonrpc":"2.0","method":"thread/start","error":{"code":-32601,"message":"Bearer secret-token at C:\\private\\file"}}"#,
    );

    let diagnostic = ring.safe_diagnostic();

    assert_eq!(diagnostic.method.as_deref(), Some("thread/start"));
    assert_eq!(diagnostic.error_code.as_deref(), Some("-32601"));
    assert_eq!(
        diagnostic.error_message.as_deref(),
        Some("Bearer [redacted] at [path]")
    );
}

#[test]
fn only_a_json_rpc_error_message_is_offered_for_storage() {
    let mut structured = StderrRing::new(512, 512);
    structured.ingest(
        br#"{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"usage limit reached"}}"#,
    );
    assert_eq!(
        structured.safe_diagnostic().json_rpc_error_message(),
        Some("usage limit reached")
    );

    let mut unstructured = StderrRing::new(512, 512);
    unstructured.ingest(b"panic: worker crashed at main.rs:12");
    let diagnostic = unstructured.safe_diagnostic();
    assert_eq!(diagnostic.json_rpc_error_message(), None);
}

#[test]
fn diagnostic_prose_requires_real_credential_syntax() {
    for input in [
        "Authorization failed for this request",
        "left == right",
        "left = right",
        r#""Authorization failed for this request""#,
        r#""Authorization:" failed for this request"#,
        "don't retry 'ordinary quoted prose'",
    ] {
        assert_eq!(sanitize_diagnostic_text(input), input);
    }
    assert_eq!(
        sanitize_diagnostic_text("KEY= value remains prose"),
        "[redacted] [redacted] remains prose"
    );
}

#[test]
fn stderr_diagnostic_reads_the_latest_json_rpc_error_after_log_lines() {
    let mut ring = StderrRing::new(4096, 1024);
    ring.ingest(b"2026-11-15T10:00:00Z INFO starting app-server\r\n");
    ring.ingest(br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"first failure"}}"#);
    ring.ingest(b"\nWARN retrying\n");
    ring.ingest(
        br#"{"jsonrpc":"2.0","method":"turn/start","error":{"code":-32000,"message":"usage limit reached"}}"#,
    );
    ring.ingest(b"\r\nINFO shutting down\n");

    let diagnostic = ring.safe_diagnostic();

    assert_eq!(diagnostic.method.as_deref(), Some("turn/start"));
    assert_eq!(diagnostic.error_code.as_deref(), Some("-32000"));
    assert_eq!(
        diagnostic.json_rpc_error_message(),
        Some("usage limit reached")
    );
}

#[test]
fn stderr_diagnostic_never_reads_a_record_cut_by_ring_eviction() {
    let record = br#"{"jsonrpc":"2.0","id":null,"error":{"code":1,"message":"quoted"}}"#;
    let retained = |prefix: &[u8]| {
        let mut ring = StderrRing::new(record.len() + 1, 1024);
        ring.ingest(prefix);
        ring.ingest(record);
        ring.ingest(b"\n");
        ring.safe_diagnostic()
    };

    assert_eq!(
        retained(b"INFO ready\n").json_rpc_error_message(),
        Some("quoted")
    );
    assert_eq!(
        retained(b"WARN upstream replied ").json_rpc_error_message(),
        None
    );
}

#[test]
fn a_structured_log_that_is_not_a_json_rpc_error_is_never_offered_for_storage() {
    for record in [
        r#"{"level":"error","error":{"message":"confidential customer prose"}}"#,
        r#"{"level":"error","error":{"code":-32000,"message":"confidential customer prose"}}"#,
        r#"{"jsonrpc":"2.0","error":{"code":-32000,"message":"confidential customer prose"}}"#,
        r#"{"jsonrpc":"1.0","id":1,"error":{"code":-32000,"message":"confidential customer prose"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":"E1","message":"confidential customer prose"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":1.5,"message":"confidential customer prose"}}"#,
        r#"{"jsonrpc":"2.0","id":{"x":1},"error":{"code":1,"message":"confidential customer prose"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":["confidential customer prose"]}}"#,
    ] {
        let mut ring = StderrRing::new(512, 512);
        ring.ingest(record.as_bytes());
        ring.ingest(b"\n");
        assert_eq!(
            ring.safe_diagnostic().json_rpc_error_message(),
            None,
            "{record}"
        );
    }
}

#[test]
fn a_line_cut_at_the_line_limit_is_never_read_as_a_record() {
    let record = br#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":"kept prefix"}}"#;
    let line = |suffix: &[u8]| {
        let mut ring = StderrRing::new(4096, record.len());
        ring.ingest(record);
        ring.ingest(suffix);
        ring.ingest(b"\n");
        ring.safe_diagnostic()
    };

    assert_eq!(line(b"").json_rpc_error_message(), Some("kept prefix"));
    assert_eq!(line(b" trailing log text").json_rpc_error_message(), None);
}

#[test]
fn a_turn_only_sees_errors_written_since_it_began() {
    let mut ring = StderrRing::new(4096, 1024);
    ring.ingest(br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"turn one failed"}}"#);
    ring.ingest(b"\nINFO turn one completed\n");
    let second_turn = ring.watermark();
    ring.ingest(b"INFO turn two started\n");

    assert_eq!(
        ring.safe_diagnostic_since(second_turn)
            .json_rpc_error_message(),
        None
    );
    assert_eq!(
        ring.safe_diagnostic().json_rpc_error_message(),
        Some("turn one failed")
    );

    ring.ingest(br#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"turn two failed"}}"#);
    ring.ingest(b"\n");
    assert_eq!(
        ring.safe_diagnostic_since(second_turn)
            .json_rpc_error_message(),
        Some("turn two failed")
    );
}

#[test]
fn the_last_words_of_an_agent_name_no_secret_and_no_person() {
    let words = |byte_limit: usize, told: &str| {
        let mut ring = StderrRing::new(byte_limit, 200);
        ring.ingest(told.as_bytes());
        ring.last_words()
    };
    let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n".repeat(50);
    let spaced: String = "token = hunter2".chars().flat_map(|c| [c, '\0']).collect();
    let evicted = format!("password:\n{}hunter2secret\n", " \n".repeat(20));
    for (byte_limit, told) in [
        (8192, format!("-----BEGIN PRIVATE KEY-----\n{key}")),
        (8192, "{ \"password\":\n\"hunter2secret\"\n}".to_owned()),
        (8192, "{ \"password\":\nhunter2secret\n".to_owned()),
        (30, evicted),
        (8192, format!("password:{}\nhunter2secret", " ".repeat(300))),
        (8192, spaced),
        (8192, "signed in as Alice.Smith@example.com".to_owned()),
        (8192, "error (alice@example.com.) hunter".to_owned()),
        (8192, "open '/Users/Alice Smith/private/x.json'".to_owned()),
        (
            8192,
            "cannot open /Users/Alice Smith/private/x.json".to_owned(),
        ),
        (8192, "cannot open \"/home/Alice Smith\"".to_owned()),
        (8192, "open '/Users/Pat O'Smith/x.json'".to_owned()),
        (8192, "open /Users/Pat O'Smith/x.json".to_owned()),
    ] {
        let shown = words(byte_limit, &told).unwrap_or_default();
        let lower = shown.to_lowercase();
        for hidden in ["miie", "hunter2", "alice", "smith", "x.json", "h u n t"] {
            assert!(!lower.contains(hidden), "{told:?} shows {shown:?}");
        }
    }
    let reason = "Error: open '/Users/Alice Smith/x.json': no such file\n    at main (x.js:1)";
    let shown = words(8192, reason);
    assert_eq!(shown.unwrap(), "Error: open '[path]': no such file");
    let cut = format!("{}\nerror: npm needs left-pad@1.3.0\nbye", "x".repeat(300));
    let shown = words(8192, &cut);
    assert_eq!(shown.unwrap(), "error: npm needs left-pad@1.3.0");
}
