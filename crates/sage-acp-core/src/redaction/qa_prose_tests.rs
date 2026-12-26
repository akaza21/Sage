use super::reply_text;

#[test]
fn prose_and_json_examples_that_mention_tokens_or_sessions_are_kept() {
    for input in [
        "If the client kills a harness while it is refreshing a token, it can corrupt the login.",
        "The reply arrives with a stop reason, such as refused or hit the token limit.",
        r#"{"jsonrpc":"2.0","id":7,"method":"session/prompt","params":{"sessionId":"sess_1","prompt":[]}}"#,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess_1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi"}}}}"#,
    ] {
        assert_eq!(reply_text(input), input);
    }
}
