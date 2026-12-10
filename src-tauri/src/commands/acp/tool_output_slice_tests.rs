use super::*;
use rusqlite::params;
use sage_acp_protocol::contract::SafeText;
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory, ToolExecution};

fn seed_tool_with_spill(
    db: &Database,
    spill: &OutputSpillStore,
    session_id: &str,
    content: &[u8],
) -> String {
    let spill_ref = spill.write_redacted(session_id, content).unwrap();
    let digest = spill_ref.digest.as_str().to_owned();
    let payload = NormalizedPayload::ToolCall {
        category: ToolCategory::Execute,
        label: SafeText::new("label", "cargo test").unwrap(),
        input_summary: Some(SafeText::new("input", "cargo test").unwrap()),
        output_summary: Some(SafeText::new("output", "tail").unwrap()),
        locations: Default::default(),
        execution: ToolExecution {
            output_truncated: true,
            output_spill: Some(Box::new(spill_ref)),
            ..ToolExecution::default()
        },
        command_activity: Default::default(),
    };
    let payload_json = serde_json::to_string(&payload).unwrap();
    let digest_hash = {
        use sha2::{Digest, Sha256};
        let mut out = String::with_capacity(64);
        for b in Sha256::digest(payload_json.as_bytes()) {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    };
    let conn = db.connection();
    conn.execute_batch(
        "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('p1','P1',1,1,1);
         INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('c1','p1',0,'C1',1,1,1);
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
           VALUES('s1','p1','c1',0,'b','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','ext','{}','active','hot',0,0,1,1,1);
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
           VALUES('p1','c1','s1',1,'running','dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',1);
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
           VALUES('t1','p1','c1','s1',1,0,'ci','completed','correlated',0,1,1,1);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('item-1','p1','c1','s1','t1',1,0,'primary','toolCall','completed','completed','ext-1',?1,?2,?3,0,1,1,1)",
        params![payload_json, payload_json.len() as i64, digest_hash],
    )
    .unwrap();
    digest
}

fn req(
    project: &str,
    chat: &str,
    session: &str,
    item: &str,
    digest: String,
    cursor: u64,
    max_bytes: Option<u32>,
) -> ToolOutputSliceRequest {
    ToolOutputSliceRequest {
        project_id: SageProjectId::parse(project).unwrap(),
        chat_id: SageChatId::parse(chat).unwrap(),
        session_id: SageAgentSessionId::parse(session).unwrap(),
        item_id: SageItemId::parse(item).unwrap(),
        digest,
        cursor,
        max_bytes,
    }
}

#[test]
fn slice_ipc_enforces_ownership_digest_bounds_and_eviction() {
    let db = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::temp_dir().join(format!("sage-slice-ipc-{}", uuid::Uuid::new_v4()));
    let spill = OutputSpillStore::new(root.clone());
    let digest = seed_tool_with_spill(&db, &spill, "s1", b"line 1\nline 2\nline 3\n");

    // Happy path read.
    let chunk = read_tool_output_slice(
        &db,
        &spill,
        &req("p1", "c1", "s1", "item-1", digest.clone(), 0, Some(7)),
    )
    .expect("first slice");
    assert_eq!(chunk.text, "line 1\n");
    assert_eq!(chunk.next, 7);
    assert_eq!(chunk.size, 21);

    // Cross-chat forged ownership is rejected.
    let err = read_tool_output_slice(
        &db,
        &spill,
        &req("p1", "c2", "s1", "item-1", digest.clone(), 0, Some(64)),
    )
    .unwrap_err();
    assert!(matches!(err, AcpIpcError::Rejected { .. }));

    // Mismatched digest is rejected.
    let err = read_tool_output_slice(
        &db,
        &spill,
        &req("p1", "c1", "s1", "item-1", "f".repeat(64), 0, Some(64)),
    )
    .unwrap_err();
    assert!(matches!(err, AcpIpcError::Rejected { .. }));

    // Path-like / invalid digest and oversized maxBytes rejected as InvalidRequest.
    let err = read_tool_output_slice(
        &db,
        &spill,
        &req(
            "p1",
            "c1",
            "s1",
            "item-1",
            "../../secret".into(),
            0,
            Some(64),
        ),
    )
    .unwrap_err();
    assert!(matches!(err, AcpIpcError::InvalidRequest { .. }));
    let err = read_tool_output_slice(
        &db,
        &spill,
        &req(
            "p1",
            "c1",
            "s1",
            "item-1",
            digest.clone(),
            0,
            Some((MAX_SLICE_BYTES as u32) + 1),
        ),
    )
    .unwrap_err();
    assert!(matches!(err, AcpIpcError::InvalidRequest { .. }));

    // Evicted blob returns Unavailable cleanly.
    spill.evict_session("s1");
    let err = read_tool_output_slice(
        &db,
        &spill,
        &req("p1", "c1", "s1", "item-1", digest, 0, Some(64)),
    )
    .unwrap_err();
    assert!(matches!(err, AcpIpcError::Unavailable { .. }));
    spill.sweep_stale();
}
