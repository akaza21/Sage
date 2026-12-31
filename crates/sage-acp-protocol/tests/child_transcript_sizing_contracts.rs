use sage_acp_protocol::{
    codex_protocol::{
        ChildItem, ChildTextRole, ChildTranscriptSnapshot, ChildTurn, MAX_SNAPSHOT_BYTES,
        encoded_envelope_bytes, encoded_item_bytes, encoded_snapshot_bytes,
        encoded_turn_framing_bytes,
    },
    contract::SafeText,
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};

fn text_item(id: &str, body: &str, role: Option<ChildTextRole>, seq: Option<u64>) -> ChildItem {
    ChildItem {
        id: id.to_owned(),
        role,
        observed_sequence: seq,
        lifecycle: ItemLifecycle::Completed,
        tool_state: None,
        payload: NormalizedPayload::Text {
            text: SafeText::new("text", body).unwrap(),
            phase: None,
        },
    }
}

fn incremental_bytes(snapshot: &ChildTranscriptSnapshot) -> usize {
    let mut total = encoded_envelope_bytes(
        &snapshot.child_thread_id,
        &snapshot.parent_thread_id,
        snapshot.retention_limited,
    )
    .unwrap();
    for (turn_idx, turn) in snapshot.turns.iter().enumerate() {
        if turn_idx > 0 {
            total += 1;
        }
        total += encoded_turn_framing_bytes(&turn.id, &turn.status).unwrap();
        for (item_idx, item) in turn.items.iter().enumerate() {
            if item_idx > 0 {
                total += 1;
            }
            total += encoded_item_bytes(item).unwrap();
        }
    }
    total
}

/// Contract 1: Incremental envelope + turn framing + item byte sum equals exact serialized
/// `ChildTranscriptSnapshot` length across empty, multi-turn, multi-item, escaped, and
/// retention-limited snapshots.
/// Contract 2: `within_bounds` enforces exact `MAX_SNAPSHOT_BYTES` without heap-serializing.
#[test]
fn incremental_child_snapshot_bytes_match_serialized_json_exactly() {
    let cases = [
        ChildTranscriptSnapshot {
            child_thread_id: "child-empty".into(),
            parent_thread_id: "parent-1".into(),
            turns: vec![],
            retention_limited: false,
        },
        ChildTranscriptSnapshot {
            child_thread_id: "child\"quote\\slash".into(),
            parent_thread_id: "parent\nline".into(),
            turns: vec![ChildTurn {
                id: "turn-1".into(),
                status: "inProgress".into(),
                items: vec![],
            }],
            retention_limited: true,
        },
        ChildTranscriptSnapshot {
            child_thread_id: "child-multi".into(),
            parent_thread_id: "parent-multi".into(),
            turns: vec![
                ChildTurn {
                    id: "t1".into(),
                    status: "completed".into(),
                    items: vec![
                        text_item(
                            "i1",
                            "hello \"world\"\n",
                            Some(ChildTextRole::User),
                            Some(1),
                        ),
                        ChildItem {
                            id: "i2".into(),
                            role: Some(ChildTextRole::Assistant),
                            observed_sequence: Some(2),
                            lifecycle: ItemLifecycle::Streaming,
                            tool_state: Some(ToolState::InProgress),
                            payload: NormalizedPayload::Text {
                                text: SafeText::new("text", "reply naïve").unwrap(),
                                phase: None,
                            },
                        },
                    ],
                },
                ChildTurn {
                    id: "t2".into(),
                    status: "failed".into(),
                    items: vec![text_item("i3", "done", None, None)],
                },
            ],
            retention_limited: false,
        },
    ];

    for snapshot in &cases {
        let exact = serde_json::to_vec(snapshot).unwrap().len();
        assert_eq!(encoded_snapshot_bytes(snapshot).unwrap(), exact);
        assert_eq!(incremental_bytes(snapshot), exact);
        assert!(snapshot.within_bounds());
    }

    let big_body = "x".repeat(65_000);
    let turns: Vec<ChildTurn> = (0..66)
        .map(|i| ChildTurn {
            id: format!("t-{i}"),
            status: "completed".into(),
            items: vec![text_item(
                &format!("i-{i}"),
                &big_body,
                None,
                Some(i as u64 + 1),
            )],
        })
        .collect();
    let oversized = ChildTranscriptSnapshot {
        child_thread_id: "child-huge".into(),
        parent_thread_id: "parent-huge".into(),
        turns,
        retention_limited: false,
    };
    let oversized_len = encoded_snapshot_bytes(&oversized).unwrap();
    assert!(oversized_len > MAX_SNAPSHOT_BYTES);
    assert_eq!(incremental_bytes(&oversized), oversized_len);
    assert!(!oversized.within_bounds());
}
