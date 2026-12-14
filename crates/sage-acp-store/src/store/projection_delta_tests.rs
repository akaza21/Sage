use super::*;
use sage_acp_protocol::contract::{
    ProjectionRevision, SageAgentSessionId, SageChatId, SageProjectId,
};

fn seed_turn(conn: &Connection) {
    conn.execute_batch(
        "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('p','P',1,1,1);
         INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('c','p',0,'C',1,1,1);
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
           VALUES('s','p','c',0,'b','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','ext','{}','active','hot',0,0,1,1,1);
         INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
           VALUES('p','c','s',1,'running','dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',1);
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at)
           VALUES('t','p','c','s',1,0,'ci','running','correlated',0,1,1);",
    )
    .unwrap();
}

fn make_event(rev: u64) -> ProjectionChangedV1 {
    ProjectionChangedV1 {
        project_id: SageProjectId::parse("p").unwrap(),
        chat_id: SageChatId::parse("c").unwrap(),
        session_id: SageAgentSessionId::parse("s").unwrap(),
        projection_revision: ProjectionRevision::new(rev).unwrap(),
        child_projection_epoch: 0,
    }
}

#[test]
fn delta_tracker_emits_append_deltas_for_streaming_text_and_full_item_on_complete() {
    let db = crate::test_database::open_database(std::path::Path::new(":memory:")).unwrap();
    let conn = db.connection();
    seed_turn(&conn);
    let mut tracker = ProjectionDeltaTracker::default();
    assert!(tracker.compute(&conn, &make_event(1)).is_none());

    // First streaming chunk includes a 4-byte emoji (UTF-16 length = 2).
    let p1 = r#"{"kind":"text","payload":{"text":"Hi 🚀"}}"#;
    let d1 = crate::store::hex_digest(p1.as_bytes());
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('i1','p','c','s','t',1,0,'primary','text','streaming',NULL,'e1',?1,?2,?3,0,1,1,NULL)",
        params![p1, p1.len() as i64, d1],
    )
    .unwrap();
    let delta1 = tracker
        .compute(&conn, &make_event(2))
        .expect("expected initial full item delta");
    assert_eq!(delta1.items.len(), 1);
    assert!(delta1.item_appends.is_empty());

    // Growing streaming text emits an append-only delta with UTF-16 offset ("Hi 🚀" => 5).
    let p2 = r#"{"kind":"text","payload":{"text":"Hi 🚀 world"}}"#;
    let d2 = crate::store::hex_digest(p2.as_bytes());
    conn.execute(
        "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,revision=1,updated_at=2 WHERE id='i1'",
        params![p2, p2.len() as i64, d2],
    )
    .unwrap();
    let delta2 = tracker
        .compute(&conn, &make_event(3))
        .expect("expected append-only delta");
    assert!(delta2.items.is_empty());
    assert_eq!(delta2.item_appends.len(), 1);
    assert_eq!(delta2.item_appends[0].item_id.as_str(), "i1");
    assert_eq!(delta2.item_appends[0].revision.get(), 1);
    assert_eq!(delta2.item_appends[0].field, "text");
    assert_eq!(delta2.item_appends[0].offset, 5);
    assert_eq!(delta2.item_appends[0].append_text, " world");

    // Completing the item emits a full ItemProjection (lifecycle transition).
    conn.execute(
        "UPDATE items SET lifecycle='completed',revision=2,updated_at=3,terminal_at=3 WHERE id='i1'",
        [],
    )
    .unwrap();
    let delta3 = tracker
        .compute(&conn, &make_event(4))
        .expect("expected full item on terminal");
    assert_eq!(delta3.items.len(), 1);
    assert!(delta3.item_appends.is_empty());
    assert_eq!(delta3.items[0].revision.get(), 2);

    // Terminal turn falls back to full page load (returns None).
    conn.execute(
        "UPDATE turns SET state='completed',terminal_at=4 WHERE id='t'",
        [],
    )
    .unwrap();
    assert!(tracker.compute(&conn, &make_event(5)).is_none());
}

#[test]
fn delta_tracker_handles_thought_append_and_non_prefix_rewrite_fallback() {
    let db = crate::test_database::open_database(std::path::Path::new(":memory:")).unwrap();
    let conn = db.connection();
    seed_turn(&conn);
    let mut tracker = ProjectionDeltaTracker::default();
    assert!(tracker.compute(&conn, &make_event(1)).is_none());

    let p1 = r#"{"kind":"thoughtSummary","payload":{"summary":"Checking"}}"#;
    let d1 = crate::store::hex_digest(p1.as_bytes());
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('th1','p','c','s','t',1,0,'primary','thoughtSummary','streaming',NULL,'e1',?1,?2,?3,0,5,5,NULL)",
        params![p1, p1.len() as i64, d1],
    )
    .unwrap();
    let delta1 = tracker.compute(&conn, &make_event(2)).expect("initial");
    assert_eq!(delta1.items.len(), 1);

    // Prefix append emits `field: "summary"`.
    let p2 = r#"{"kind":"thoughtSummary","payload":{"summary":"Checking tests"}}"#;
    let d2 = crate::store::hex_digest(p2.as_bytes());
    conn.execute(
        "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,revision=1,updated_at=5 WHERE id='th1'",
        params![p2, p2.len() as i64, d2],
    )
    .unwrap();
    let delta2 = tracker.compute(&conn, &make_event(3)).expect("append");
    assert!(delta2.items.is_empty());
    assert_eq!(delta2.item_appends.len(), 1);
    assert_eq!(delta2.item_appends[0].field, "summary");
    assert_eq!(delta2.item_appends[0].offset, "Checking".len());
    assert_eq!(delta2.item_appends[0].append_text, " tests");

    // Non-prefix rewrite falls back to full ItemProjection cleanly.
    let p3 = r#"{"kind":"thoughtSummary","payload":{"summary":"Revised plan"}}"#;
    let d3 = crate::store::hex_digest(p3.as_bytes());
    conn.execute(
        "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,revision=2,updated_at=6 WHERE id='th1'",
        params![p3, p3.len() as i64, d3],
    )
    .unwrap();
    let delta3 = tracker.compute(&conn, &make_event(4)).expect("rewrite");
    assert_eq!(delta3.items.len(), 1);
    assert!(delta3.item_appends.is_empty());
    assert_eq!(delta3.items[0].revision.get(), 2);
}

#[test]
fn delta_tracker_preserves_file_edit_diff_counts_across_running_approval_and_complete() {
    use crate::projection::ToolPresentation;
    use sage_acp_protocol::{
        contract::{BoundedVec, SafeText},
        declared_test::CommandActivity,
        intent::{
            FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
            SafeResourceRef, ToolCategory, ToolExecution,
        },
    };

    let db = crate::test_database::open_database(std::path::Path::new(":memory:")).unwrap();
    let conn = db.connection();
    seed_turn(&conn);
    conn.execute(
        "INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal)
         VALUES('r1','p','/repo','/repo',0)",
        [],
    )
    .unwrap();
    let mut tracker = ProjectionDeltaTracker::default();
    assert!(tracker.compute(&conn, &make_event(1)).is_none());

    let loc = SafeResourceLocation::Resource {
        resource: SafeResourceRef::new(SageRootId::parse("r1").unwrap(), "src/lib.rs").unwrap(),
    };
    let tool_p = serde_json::to_string(&NormalizedPayload::ToolCall {
        category: ToolCategory::Edit,
        label: SafeText::new("label", "Edit src/lib.rs").unwrap(),
        input_summary: None,
        output_summary: None,
        locations: BoundedVec::new("locations", vec![loc.clone()]).unwrap(),
        command_activity: CommandActivity::default(),
        execution: ToolExecution::default(),
    })
    .unwrap();
    let tool_d = crate::store::hex_digest(tool_p.as_bytes());
    let diff_p = serde_json::to_string(&NormalizedPayload::file_summary_only(
        FileChangeFacts {
            resource: loc,
            summary: SafeText::new("summary", "Updated src/lib.rs").unwrap(),
            additions: Some(5),
            deletions: Some(2),
            operation: FileChangeOperation::Updated,
        },
        false,
    ))
    .unwrap();
    let diff_d = crate::store::hex_digest(diff_p.as_bytes());
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('tc1','p','c','s','t',1,0,'primary','toolCall','streaming','inProgress','e1',?1,?2,?3,0,1,1,NULL)",
        params![tool_p, tool_p.len() as i64, tool_d],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('df1','p','c','s','t',1,1,'primary','fileChangeDiff','completed',NULL,'e2',?1,?2,?3,0,1,1,1)",
        params![diff_p, diff_p.len() as i64, diff_d],
    )
    .unwrap();
    // Initial diff insertion is delta-ineligible -> triggers full page reload and records revisions.
    assert!(tracker.compute(&conn, &make_event(2)).is_none());

    // Subsequent state-only updates to the file tool (running -> waitingForApproval -> completed)
    // must keep the merged +5/-2 counts on the delta path instead of overwriting with None.
    for (rev, lifecycle, tool_state, terminal_at) in [
        (1i64, "streaming", "inProgress", None::<i64>),
        (2, "streaming", "waitingForApproval", None),
        (3, "completed", "completed", Some(4)),
    ] {
        conn.execute(
            "UPDATE items SET lifecycle=?1,tool_state=?2,revision=?3,updated_at=?3,terminal_at=?4 WHERE id='tc1'",
            params![lifecycle, tool_state, rev, terminal_at],
        )
        .unwrap();
        let delta = tracker
            .compute(&conn, &make_event(2 + rev as u64))
            .expect("tool state update should emit enriched delta");
        assert_eq!(delta.items.len(), 1);
        match &delta.items[0].content {
            ItemContent::ToolCall {
                presentation:
                    ToolPresentation::Edit {
                        additions,
                        deletions,
                        ..
                    },
                ..
            } => {
                assert_eq!(*additions, Some(5), "state={tool_state}");
                assert_eq!(*deletions, Some(2), "state={tool_state}");
            }
            other => panic!("expected enriched Edit tool presentation, got {other:?}"),
        }
    }
}
