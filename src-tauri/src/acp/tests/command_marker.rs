use serde_json::json;

#[test]
fn command_marker_is_native_only_and_survives_host_prompt_clones() {
    let mut prompt = crate::acp::transcript_quote::Prompt::new("prompt", "/plan task").unwrap();
    prompt.command_revision = Some(7);
    assert_eq!(prompt.clone().command_revision, Some(7));
    let wire = serde_json::to_value(&prompt).unwrap();
    assert_eq!(wire, json!("/plan task"));
    let decoded: crate::acp::transcript_quote::Prompt = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded.command_revision, None);
}
