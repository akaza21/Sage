use super::*;
use crate::{
    projection::ToolPresentation,
    store::test_fixtures::{chat, live_session, project},
};

struct Stream {
    connection: Connection,
    tracker: ProjectionDeltaTracker,
}

impl Stream {
    fn new() -> Self {
        let connection = live_session();
        connection
            .execute_batch(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at)
                 VALUES('t','project-one','chat-one','session-one',1,0,'intent','running','correlated',1,1);",
            )
            .unwrap();
        let mut stream = Self {
            connection,
            tracker: ProjectionDeltaTracker::default(),
        };
        assert!(stream.delta().is_none());
        stream
    }

    fn delta(&mut self) -> Option<ProjectionDeltaV1> {
        let event = ProjectionChangedV1 {
            project_id: project(),
            chat_id: chat(),
            session_id: SageAgentSessionId::parse("session-one").unwrap(),
            projection_revision: ProjectionRevision::new(1).unwrap(),
            child_projection_epoch: 0,
        };
        self.tracker.compute(&self.connection, &event)
    }

    fn insert(&self, id: &str, kind: &str, lifecycle: &str, tool: Option<&str>, payload: &str) {
        self.connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
                 VALUES(?1,'project-one','chat-one','session-one','t',1,(SELECT COUNT(*) FROM items),'primary',?2,?3,?4,?1,?5,?6,?7,1,1,iif(?3='completed',1,NULL))",
                params![id, kind, lifecycle, tool, payload, payload.len() as i64, crate::store::hex_digest(payload.as_bytes())],
            )
            .unwrap();
    }

    fn rewrite(&self, payload: &str) {
        self.connection
            .execute(
                "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,revision=revision+1",
                params![payload, payload.len() as i64, crate::store::hex_digest(payload.as_bytes())],
            )
            .unwrap();
    }
}

#[test]
fn a_growing_text_streams_only_its_new_characters() {
    for (kind, field, utf16_offset) in [("text", "text", 5), ("thoughtSummary", "summary", 5)] {
        let payload =
            |body: &str| serde_json::json!({"kind": kind, "payload": {field: body}}).to_string();
        let mut stream = Stream::new();
        stream.insert("i", kind, "streaming", None, &payload("Hi 🚀"));
        assert_eq!(stream.delta().unwrap().items.len(), 1, "{kind}");

        stream.rewrite(&payload("Hi 🚀 world"));
        let grown = stream.delta().unwrap();
        assert!(grown.items.is_empty(), "{kind}");
        let append = &grown.item_appends[0];
        assert_eq!(
            (append.field, append.offset, append.append_text.as_str()),
            (field, utf16_offset, " world")
        );
        assert_eq!(append.revision.get(), 1, "{kind}");

        stream.rewrite(&payload("Something else"));
        let rewritten = stream.delta().unwrap();
        assert!(rewritten.item_appends.is_empty(), "{kind}");
        assert_eq!(rewritten.items[0].revision.get(), 2, "{kind}");

        stream
            .connection
            .execute(
                "UPDATE items SET lifecycle='completed',revision=3,terminal_at=3",
                [],
            )
            .unwrap();
        assert_eq!(stream.delta().unwrap().items[0].revision.get(), 3, "{kind}");
        stream
            .connection
            .execute("UPDATE turns SET state='completed',terminal_at=4", [])
            .unwrap();
        assert!(stream.delta().is_none(), "{kind}");
    }
}

#[test]
fn a_file_edit_keeps_its_line_counts_while_it_waits_and_completes() {
    let mut stream = Stream::new();
    let resource =
        r#"{"kind":"resource","resource":{"rootId":"root-one","relativePath":"src/lib.rs"}}"#;
    let edit = format!(
        r#"{{"kind":"toolCall","payload":{{"category":"edit","label":"Edit src/lib.rs","locations":[{resource}]}}}}"#
    );
    let diff = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{resource},"summary":"Updated","additions":5,"deletions":2,"operation":"updated","truncated":false}}}}"#
    );
    stream.insert("edit", "toolCall", "streaming", Some("inProgress"), &edit);
    stream.insert("diff", "fileChangeDiff", "completed", None, &diff);
    assert!(stream.delta().is_none());
    for (lifecycle, tool_state) in [
        ("streaming", "inProgress"),
        ("streaming", "waitingForApproval"),
        ("completed", "completed"),
    ] {
        stream
            .connection
            .execute(
                "UPDATE items SET lifecycle=?1,tool_state=?2,revision=revision+1,terminal_at=iif(?1='completed',4,NULL)
                 WHERE id='edit'",
                [lifecycle, tool_state],
            )
            .unwrap();
        let delta = stream.delta().unwrap();
        assert!(
            matches!(
                &delta.items[0].content,
                ItemContent::ToolCall {
                    presentation: ToolPresentation::Edit {
                        additions: Some(5),
                        deletions: Some(2),
                        ..
                    },
                    ..
                }
            ),
            "{tool_state}"
        );
    }
}
