mod translator {
    use sage_acp_core::ResourceMapper;
    use sage_acp_protocol::intent::NormalizedPayload;
    use sage_binding_acp::{StandardAcpEvent, StandardAcpTranslator, profile_for};
    use serde_json::{Value, json};

    mod latest_tools;
    mod permission_summary;
    mod silent_subagents;

    fn antigravity_turn() -> StandardAcpTranslator {
        let profile = profile_for("antigravity").expect("antigravity profile");
        let mut translator = StandardAcpTranslator::new(profile, "session-1").expect("translator");
        translator.begin_prompt("prompt-1").expect("prompt");
        translator
    }

    fn send(
        translator: &mut StandardAcpTranslator,
        resources: &impl ResourceMapper,
        update: Value,
    ) -> Vec<NormalizedPayload> {
        let events = translator
            .translate_notification_value(
                json!({"method": "session/update",
                    "params": {"sessionId": "session-1", "update": update}}),
                resources,
            )
            .expect("update translates");
        payloads(events)
    }

    fn ask(
        translator: &mut StandardAcpTranslator,
        tool_call: Value,
        options: Value,
    ) -> Vec<NormalizedPayload> {
        let events = translator
            .translate_permission_request_value(
                json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission",
                    "params": {"sessionId": "session-1", "toolCall": tool_call, "options": options}}),
            )
            .expect("permission request translates");
        payloads(events)
    }

    fn payloads(events: Vec<StandardAcpEvent>) -> Vec<NormalizedPayload> {
        events
            .into_iter()
            .filter_map(|event| match event {
                StandardAcpEvent::Item { payload, .. } => Some(payload),
                _ => None,
            })
            .collect()
    }
}
