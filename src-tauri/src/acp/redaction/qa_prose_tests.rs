//! QA-5: assistant prose and JSON-RPC examples that mention tokens or example
//! session IDs must reach the transcript unchanged, while real secrets stay
//! redacted.
use super::reply_text;

fn assert_kept(input: &str) {
    let output = reply_text(input);
    assert_eq!(output, input, "prose was rewritten");
}

#[test]
fn qa5_word_after_token_comma_is_kept() {
    assert_kept(
        "If the client kills a harness while it is refreshing a token, it can corrupt the stored login.",
    );
}

#[test]
fn qa5_token_limit_is_kept() {
    assert_kept(
        "The reply arrives with a stop reason, such as finished normally, cancelled, refused or hit the token limit.",
    );
}

#[test]
fn qa5_session_id_in_json_example_is_kept() {
    assert_kept(
        r#"{"jsonrpc":"2.0","id":7,"method":"session/prompt","params":{"sessionId":"sess_1","prompt":[]}}"#,
    );
}

#[test]
fn qa5_session_update_json_example_is_kept() {
    assert_kept(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess_1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi"}}}}"#,
    );
}

#[test]
fn qa5_real_secret_is_still_hidden() {
    let output = reply_text("export OPENAI_API_KEY=sk-live-0123456789abcdef");
    assert!(!output.contains("sk-live-0123456789abcdef"));
}
