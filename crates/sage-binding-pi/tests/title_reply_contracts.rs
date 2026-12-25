use sage_binding_pi::parse_title_reply_stream;
use serde_json::json;

#[tokio::test]
async fn pi_title_reply_handles_large_rpc_frames_markdown_and_fallbacks() {
    let message_end = |stop_reason: &str, text: &str| {
        json!({"type": "message_end", "message": {"role": "assistant", "stopReason": stop_reason,
            "content": [{"type": "text", "text": text}]}})
    };
    let large_update = json!({"type": "message_update", "assistantMessageEvent": {
        "type": "text_delta", "delta": "Plan contract test", "partial": "x".repeat(24 * 1024)}});
    let oversized_end = json!({"type": "agent_end", "willRetry": false,
        "messages": [{"pad": "y".repeat(140 * 1024)}]});
    let bold = message_end("stop", "**Plan contract test**");
    let prefixed = message_end("end_turn", "Title: Audit render_turn flow");
    let chatty = message_end(
        "stop",
        "Fix browser typing on Windows GPUI. Here is a detailed explanation of why input events were dropped across multiple frames and how to verify the input handler end to end in the desktop app.",
    );
    let refusal = message_end("stop", "I cannot comply with that request.");
    let answer = message_end(
        "stop",
        "Sure, here is how Cargo workspaces organize crates.",
    );
    let rejected = json!({"type": "response", "command": "prompt", "success": false});
    let settled = json!({"type": "agent_settled"});
    let cases = [
        (
            "banner, large update, bold title, oversized end",
            format!("startup banner\n{large_update}\n{bold}\n{oversized_end}\n"),
            Some("Plan contract test"),
        ),
        (
            "title prefix",
            format!("{prefixed}\n"),
            Some("Audit render_turn flow"),
        ),
        (
            "first sentence",
            format!("{chatty}\n"),
            Some("Fix browser typing on Windows GPUI"),
        ),
        (
            "text delta without message_end",
            format!("{large_update}\n"),
            Some("Plan contract test"),
        ),
        ("rejected prompt", format!("{rejected}\n{bold}\n"), None),
        ("refusal", format!("{refusal}\n"), None),
        ("conversational answer", format!("{answer}\n"), None),
    ];

    for (name, stream, want) in cases {
        let stream = format!("{stream}{settled}\n");
        let title = parse_title_reply_stream(stream.as_bytes()).await;
        assert_eq!(title.as_deref(), want, "{name}");
    }
}
