use super::*;
use rusqlite::params;
use sage_acp_core::background_output::{file_identity, remember};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId},
    intent::ToolCategory,
};

fn owner() -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse("project-one").unwrap(),
        chat_id: SageChatId::parse("chat-one").unwrap(),
        session_id: SageAgentSessionId::parse("session-one").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
}

/// A session whose harness thread is `thread`, with one stored command row.
fn seeded(thread: &str, negotiated: bool, output: &str) -> sage_db::database::Database {
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let capabilities = format!(r#"{{"backgroundTaskOutputRead":{negotiated}}}"#);
    let payload = serde_json::to_string(&NormalizedPayload::ToolCall {
        category: ToolCategory::Execute,
        label: SafeText::new("label", "Run").unwrap(),
        input_summary: Some(SafeText::new("input", "npm run dev").unwrap()),
        output_summary: Some(SafeText::new("output", output).unwrap()),
        locations: Default::default(),
        command_activity: Default::default(),
        execution: Default::default(),
    })
    .unwrap();
    let connection = database.connection();
    connection
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project-one','P',1,1,1);
             INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('chat-one','project-one',0,'C',0,1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at) VALUES('session-one','project-one','chat-one',0,'binding','{digest}','{thread}','{capabilities}','active','hot',0,0,0,1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at) VALUES('project-one','chat-one','session-one',1,'running','{digest}',1);
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at) VALUES('turn-one','project-one','chat-one','session-one',1,0,'intent-one','running','correlated',0,1,1);",
            digest = "a".repeat(64),
        ))
        .unwrap();
    connection
        .execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at) VALUES('item-one','project-one','chat-one','session-one','turn-one',1,0,'primary',NULL,'toolCall','completed','completed','call_dev',?1,?2,?3,0,1,1,1)",
            params![payload, payload.len() as i64, "b".repeat(64)],
        )
        .unwrap();
    drop(connection);
    database
}

#[test]
fn a_codex_terminal_reads_its_stored_command_row_from_a_cursor() {
    let thread = format!("thread-{}", uuid::Uuid::new_v4());
    let database = seeded(&thread, true, "ready on port 5173\n");
    remember(
        &thread,
        "proc-7",
        OutputSource::CommandItem {
            external_item_id: "call_dev".into(),
        },
    );
    let connection = database.connection();
    let first = read_output(&connection, &owner(), "proc-7", 0).unwrap();
    assert_eq!(
        (first.text.as_str(), first.next),
        ("ready on port 5173\n", 19)
    );
    let idle = read_output(&connection, &owner(), "proc-7", first.next).unwrap();
    assert_eq!(idle.text, "");
    assert_eq!(
        read_output(&connection, &owner(), "proc-unknown", 0),
        Err(OutputReadError::Unknown)
    );
    sage_acp_core::background_output::forget_session(&thread);
    assert_eq!(
        read_output(&connection, &owner(), "proc-7", 0),
        Err(OutputReadError::Unknown),
        "an ended runtime's tasks are gone"
    );
}

#[test]
fn a_session_that_did_not_negotiate_the_read_reads_nothing() {
    let thread = format!("thread-{}", uuid::Uuid::new_v4());
    let database = seeded(&thread, false, "secret");
    remember(
        &thread,
        "proc-7",
        OutputSource::CommandItem {
            external_item_id: "call_dev".into(),
        },
    );
    assert_eq!(
        read_output(&database.connection(), &owner(), "proc-7", 0),
        Err(OutputReadError::Unknown)
    );
    sage_acp_core::background_output::forget_session(&thread);
}

#[test]
fn a_claude_task_reads_only_the_file_its_report_named() {
    let session = format!("claude-{}", uuid::Uuid::new_v4());
    let database = seeded(&session, true, "");
    let directory = std::env::temp_dir().join(format!("sage-task-ipc-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("b1.output");
    std::fs::write(&path, "done\n").unwrap();
    remember(
        &session,
        "task:b1",
        OutputSource::File {
            identity: file_identity(&path).unwrap(),
            path: path.clone(),
        },
    );
    let read = read_output(&database.connection(), &owner(), "task:b1", 0).unwrap();
    assert_eq!(read.text, "done\n");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        read_output(&database.connection(), &owner(), "task:b1", 0),
        Err(OutputReadError::Changed)
    );
    sage_acp_core::background_output::forget_session(&session);
    std::fs::remove_dir_all(directory).unwrap();
}
