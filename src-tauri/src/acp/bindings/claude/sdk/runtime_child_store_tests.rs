//! A Claude Code subagent, as the SDK wire reports it, reaches the store as a
//! child transcript that Sage's child read serves.

use super::*;
use crate::acp::{
    runtime::{
        ActiveTurnIntent, AdapterPump, EgressTransport, JournalHandle, ProjectionMailbox,
        SessionPumpIntent, SqliteAdapterBatchJournal,
    },
    service::{AcpService, ChildTranscriptRead},
    store::{DatabaseAcpStore, child_transcript::ChildTranscriptScope},
    transport::FrameWriteOutcome,
};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{SageChatId, SageProjectId, SageTurnId},
    intent::ExternalId,
    scheduler::RuntimeOwner,
};

const SAGE_SESSION: &str = "session-claude-sdk";

struct Sink;

impl EgressTransport for Sink {
    fn write(&mut self, _: &crate::acp::transport::OutboundFrame) -> FrameWriteOutcome {
        FrameWriteOutcome::Complete
    }
}

/// The service opens first, as it does at startup, so its recovery sweep sees
/// none of the running session it then serves.
fn seeded(external: &str, capabilities: &str) -> (sage_db::database::Database, AcpService) {
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let service = AcpService::new(database.clone()).unwrap();
    database
        .connection()
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project-one','Subagents',1,1,1);
             INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal) VALUES('root-one','project-one','C:/w','c:/w',0);
             INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('chat-one','project-one',0,'Subagents',0,1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at) VALUES('{SAGE_SESSION}','project-one','chat-one',0,'{binding}','{digest}','{external}','{capabilities}','active','hot',0,0,0,1,1);
             INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at) VALUES('project-one','chat-one','{SAGE_SESSION}',0,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at) VALUES('project-one','chat-one','{SAGE_SESSION}',1,'running','{artifact}',1);
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at) VALUES('turn-one','project-one','chat-one','{SAGE_SESSION}',1,0,'intent-one','sending','completeBytes',0,1,1);
             INSERT INTO acp_project_usage VALUES('project-one',1,1,1,0,0,0,0);
             INSERT INTO acp_session_usage VALUES('project-one','chat-one','{SAGE_SESSION}',1,0,0,0,0,0,0);
             UPDATE acp_store_usage SET chat_count=1,session_count=1,turn_count=1 WHERE singleton=1;",
            binding = crate::acp::bindings::claude::sdk::CLAUDE_SDK_BINDING_ID,
            digest = "07".repeat(32),
            artifact = "d".repeat(64),
        ))
        .unwrap();
    (database, service)
}

#[test]
fn a_claude_code_subagent_on_the_wire_is_stored_and_served_by_the_child_read() {
    let runtime = ready();
    let capabilities = runtime.capabilities().unwrap();
    assert!(capabilities.child_transcript_read);
    let external = runtime.launch.as_ref().unwrap().session_id.clone();
    let (database, service) = seeded(&external, &serde_json::to_string(&capabilities).unwrap());
    let intent = SessionPumpIntent {
        binding_digest: [7; 32],
        project_id: SageProjectId::parse("project-one").unwrap(),
        chat_id: SageChatId::parse("chat-one").unwrap(),
        session_id: SageAgentSessionId::parse(SAGE_SESSION).unwrap(),
        external_session_id: ExternalId::new("externalSessionId", external.clone()).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
    .bind_turn(ActiveTurnIntent::store_minted(SageTurnId::parse("turn-one").unwrap()).unwrap());
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(database.clone()));
        let task = runner.spawn();
        let mut pump = AdapterPump::new(
            runtime,
            SqliteAdapterBatchJournal::new(handle.clone(), intent.clone()),
            Mapper,
            Arc::new(ProjectionMailbox::default()),
            intent,
        )
        .unwrap();
        pump.queue_prompt(
            Prompt::new("prompt", "Find the tests").unwrap(),
            &RequiredText::new("clientMessageId", "turn-one").unwrap(),
            sage_acp_protocol::access_mode::SessionAccessMode::Ask,
        )
        .unwrap();
        pump.flush_one(&mut Sink).unwrap();
        // The frames Claude Code writes for an `Agent` call when it forwards
        // subagent text (`CLAUDE_CODE_FORWARD_SUBAGENT_TEXT`).
        let wire = [
            json!({"type":"system","subtype":"init","session_id":external}),
            json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_task","name":"Agent",
                "input":{"description":"Find the tests","prompt":"List the test files","subagent_type":"Explore"}}]}}),
            json!({"type":"assistant","parent_tool_use_id":"toolu_task","uuid":"u1","message":{"id":"s1","content":[
                {"type":"text","text":"Looking for tests"},
                {"type":"tool_use","id":"sub-1","name":"Glob","input":{"pattern":"**/*.test.ts"}}]}}),
            json!({"type":"user","parent_tool_use_id":"toolu_task","message":{"content":[{"type":"tool_result","tool_use_id":"sub-1","content":"a.test.ts"}]}}),
            json!({"type":"assistant","parent_tool_use_id":"toolu_task","uuid":"u2","message":{"id":"s2","content":[{"type":"text","text":"One test file: a.test.ts"}]}}),
            json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"toolu_task","content":"One test file: a.test.ts"}]}}),
            json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":2}}),
        ];
        for (index, sdk) in wire.into_iter().enumerate() {
            let mut bytes = serde_json::to_vec(&sdk).unwrap();
            bytes.push(b'\n');
            assert!(pump.push_stdout_chunk(&bytes, 10 + index as i64).await.unwrap());
        }
        handle.close_when_drained();
        task.await.unwrap();
    });

    let item_id: String = database
        .connection()
        .query_row(
            "SELECT item_id FROM acp_child_thread_bindings WHERE native_child_thread_id='toolu_task'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let scope = ChildTranscriptScope {
        owner: RuntimeOwner {
            project_id: SageProjectId::parse("project-one").unwrap(),
            chat_id: SageChatId::parse("chat-one").unwrap(),
            session_id: SageAgentSessionId::parse(SAGE_SESSION).unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        item_id,
        child_thread_id: "toolu_task".into(),
        parent_thread_id: external,
    };
    let snapshot = match service.read_child_transcript(scope) {
        Ok(ChildTranscriptRead::Current(snapshot)) => snapshot,
        Ok(_) => panic!("a running session's subagent read as earlier or too large"),
        Err(error) => panic!("the child read failed: {error}"),
    };
    assert_eq!(snapshot.turns.len(), 1);
    let turn = &snapshot.turns[0];
    assert_eq!(turn.status, "completed");
    let texts: Vec<_> = turn
        .items
        .iter()
        .filter_map(|item| match &item.payload {
            NormalizedPayload::Text { text } => Some((item.role, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        [
            (Some(ChildTextRole::User), "List the test files"),
            (Some(ChildTextRole::Assistant), "Looking for tests"),
            (Some(ChildTextRole::Assistant), "One test file: a.test.ts"),
        ]
    );
    assert!(turn.items.iter().any(
        |item| item.id == "sub-1" && matches!(item.payload, NormalizedPayload::ToolCall { .. })
    ));
}
