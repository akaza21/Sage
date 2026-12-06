use crate::acp::core::session_action::SessionAction;
use serde_json::json;

#[test]
fn an_action_turn_keeps_its_action_beside_the_prompt_text() {
    let action: SessionAction =
        serde_json::from_value(json!({"kind":"review","target":{"kind":"uncommittedChanges"}}))
            .unwrap();
    let mut prompt =
        crate::acp::transcript_quote::Prompt::new("prompt", action.prompt_text()).unwrap();
    prompt.action = Some(action.clone());
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE items(session_id TEXT,turn_id TEXT,ordinal INTEGER,kind TEXT,payload_json TEXT,payload_bytes INTEGER);
             CREATE TABLE session_facts(session_id TEXT,turn_id TEXT,kind TEXT);",
        )
        .unwrap();
    let payload = json!({"kind":"text","payload":prompt.user_payload()}).to_string();
    connection
        .execute(
            "INSERT INTO items VALUES ('session','turn',0,'text',?1,?2)",
            rusqlite::params![payload, payload.len() as i64],
        )
        .unwrap();
    let metadata =
        crate::acp::store::prompt_metadata::load_prompt_metadata(&connection, "turn").unwrap();
    assert_eq!(
        metadata.session_action,
        Some(serde_json::to_value(&action).unwrap())
    );
    assert!(crate::acp::store::decode_payload(&payload).is_ok());
    let plain = crate::acp::transcript_quote::Prompt::new("prompt", "/review").unwrap();
    assert!(plain.user_payload().get("sessionAction").is_none());
}

#[test]
fn a_stored_action_this_build_does_not_run_still_loads_as_stored() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE items(session_id TEXT,turn_id TEXT,ordinal INTEGER,kind TEXT,payload_json TEXT,payload_bytes INTEGER);
             CREATE TABLE session_facts(session_id TEXT,turn_id TEXT,kind TEXT);",
        )
        .unwrap();
    let payload = json!({"kind":"text","payload":{"role":"user","text":"/review main",
        "sessionAction":{"kind":"review","target":{"kind":"baseBranch","branch":"main"}}}})
    .to_string();
    connection
        .execute(
            "INSERT INTO items VALUES ('session','turn',0,'text',?1,?2)",
            rusqlite::params![payload, payload.len() as i64],
        )
        .unwrap();
    let action = crate::acp::store::prompt_metadata::load_prompt_metadata(&connection, "turn")
        .unwrap()
        .session_action;
    assert_eq!(
        action,
        Some(json!({"kind":"review","target":{"kind":"baseBranch","branch":"main"}}))
    );
    assert!(crate::acp::store::decode_payload(&payload).is_ok());
}
