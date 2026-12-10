use serde_json::{Map, Value, json};

use crate::{
    AdapterEvent, EgressToken, HeldOutput, IncrementalFrameDecoder, OutboundFrame, StructuralError,
    TOOL_LEDGER_TOMBSTONE_CAPACITY, TRUNCATED_PAYLOAD_SUFFIX, ToolInsertOutcome, ToolLedger,
    ToolLookup, bounded_redacted_output, bounded_redacted_safe_text, compact_dense_frame,
    compact_dense_value, validate_structure,
};

use super::DenseSchema;

fn make_raw_frame(raw: &str) -> crate::Frame {
    let mut bytes = raw.as_bytes().to_vec();
    bytes.push(b'\n');
    let mut decoder = IncrementalFrameDecoder::new();
    let mut out = None;
    for chunk in bytes.chunks(8 * 1024) {
        if let Some(frame) = decoder.push_chunk(chunk).unwrap() {
            out = Some(frame);
        }
    }
    out.expect("frame")
}

fn make_frame(value: &Value) -> crate::Frame {
    let raw = serde_json::to_string(value).unwrap();
    make_raw_frame(&raw)
}

#[test]
fn dense_schema_recursively_compacts_arrays_deep_subtrees_and_objects_while_preserving_protected_keys()
 {
    // Build a deeply nested (> 32) + wide array (> 512) + wide object (> 256) frame.
    let mut deep = Value::String("leaf".to_owned());
    for _ in 0..45 {
        deep = json!({ "nested": [deep] });
    }
    let mut wide_obj = Map::new();
    for idx in 0..300 {
        wide_obj.insert(format!("k{idx:03}"), Value::from(idx));
    }
    wide_obj.insert("toolCallId".to_owned(), json!("call-preserved-99"));
    wide_obj.insert("_meta".to_owned(), json!({"huge": vec![1; 600]}));
    wide_obj.insert("rawOutput".to_owned(), json!({"items": vec!["x"; 600]}));

    let raw = json!({
        "jsonrpc": "2.0",
        "id": 77,
        "method": "session/request_permission",
        "params": {
            "sessionId": "sess-1",
            "toolCall": wide_obj,
            "deep": deep,
            "entries": (0..700).collect::<Vec<u32>>(),
            "longText": "z".repeat(20_000),
        }
    });
    let frame = make_frame(&raw);
    let err = validate_structure(&frame).expect_err("raw frame violates structural bounds");
    assert!(err.is_density_overflow(), "unexpected error: {err:?}");

    let (compacted, report) =
        compact_dense_frame(&frame, err, &DenseSchema::ACP).expect("compacts density overflow");
    assert!(report.compacted);
    assert!(report.pruned_keys >= 1);
    assert!(report.truncated_arrays >= 1);
    assert!(report.truncated_objects >= 1);
    assert!(report.previewed_subtrees >= 2);
    assert!(report.truncated_strings >= 1);

    // Correlation / protected fields survive intact.
    assert_eq!(compacted["id"], 77);
    assert_eq!(compacted["method"], "session/request_permission");
    assert_eq!(compacted["params"]["sessionId"], "sess-1");
    assert_eq!(
        compacted["params"]["toolCall"]["toolCallId"],
        "call-preserved-99"
    );
    assert!(compacted["params"]["toolCall"].get("_meta").is_none());
    let raw_out = compacted["params"]["toolCall"]["rawOutput"]
        .as_str()
        .expect("rawOutput collapsed to bounded preview string");
    assert!(raw_out.len() <= DenseSchema::ACP.max_string_bytes);
    assert!(raw_out.ends_with(TRUNCATED_PAYLOAD_SUFFIX));

    // Compacted result strictly passes `validate_structure`!
    let compacted_frame = make_frame(&compacted);
    validate_structure(&compacted_frame).expect("compacted frame must pass validate_structure");

    // Non-density errors (syntax / duplicate key) are never compacted.
    assert!(
        compact_dense_frame(&frame, StructuralError::DuplicateKey, &DenseSchema::ACP).is_none()
    );
    assert!(compact_dense_frame(&frame, StructuralError::Syntax, &DenseSchema::ACP).is_none());
}

#[test]
fn dense_compactor_rejects_duplicate_keys_and_bad_method_after_dense_subtree() {
    let deep = format!("{}0{}", "[".repeat(40), "]".repeat(40));

    // Duplicate key placed AFTER a depth-overflow subtree: strict decode stops
    // on `Depth`, so `compact_dense_frame` must still reject the duplicate key.
    let dup_raw = format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"x":{deep},"sessionId":"a","sessionId":"b"}}}}"#
    );
    let dup_frame = make_raw_frame(&dup_raw);
    assert_eq!(validate_structure(&dup_frame), Err(StructuralError::Depth));
    assert!(compact_dense_frame(&dup_frame, StructuralError::Depth, &DenseSchema::ACP).is_none());

    // Non-string `method` placed AFTER a depth-overflow subtree.
    let bad_method_type_raw = format!(r#"{{"jsonrpc":"2.0","params":{{"x":{deep}}},"method":7}}"#);
    let bad_method_type_frame = make_raw_frame(&bad_method_type_raw);
    assert_eq!(
        validate_structure(&bad_method_type_frame),
        Err(StructuralError::Depth)
    );
    assert!(
        compact_dense_frame(
            &bad_method_type_frame,
            StructuralError::Depth,
            &DenseSchema::ACP
        )
        .is_none()
    );

    // Oversize `method` (> 128 bytes) placed AFTER a depth-overflow subtree.
    let long_method = "m".repeat(129);
    let long_method_raw =
        format!(r#"{{"jsonrpc":"2.0","params":{{"x":{deep}}},"method":"{long_method}"}}"#);
    let long_method_frame = make_raw_frame(&long_method_raw);
    assert_eq!(
        validate_structure(&long_method_frame),
        Err(StructuralError::Depth)
    );
    assert!(
        compact_dense_frame(
            &long_method_frame,
            StructuralError::Depth,
            &DenseSchema::ACP
        )
        .is_none()
    );
}

#[test]
fn dense_schema_enforces_node_budget_on_exponential_branching() {
    let mut tree = json!([1, 2, 3, 4]);
    for _ in 0..8 {
        tree = json!([tree.clone(), tree.clone(), tree]);
    }
    let mut payload = json!({
        "type": "agent_end",
        "messages": tree,
    });
    let report = compact_dense_value(&mut payload, &DenseSchema::PI);
    assert!(report.compacted);
    assert_eq!(payload["type"], "agent_end");
    let frame = make_frame(&payload);
    validate_structure(&frame).expect("budgeted tree passes validate_structure");
}

#[test]
fn tool_ledger_evicts_oldest_terminal_by_sequence_respects_pins_and_bounds_tombstones() {
    let mut ledger = ToolLedger::new(512);

    // Insert 600 tools in REVERSE lexical order ("t-0600" down to "t-0001") so
    // lexical BTreeMap order disagrees with insertion order!
    // Pin tool #0 ("t-0600") and leave tool #1 ("t-0599") active (non-terminal).
    let mut evicted_ids = Vec::new();
    for idx in 0..600_u32 {
        let id = format!("t-{:04}", 600 - idx);
        match ledger.insert(id.clone(), idx) {
            ToolInsertOutcome::Inserted => {}
            ToolInsertOutcome::Evicted { id: victim, .. } => evicted_ids.push(victim),
            ToolInsertOutcome::ActiveCapReached => panic!("terminal tools should be evictable"),
        }
        if idx == 0 {
            assert!(ledger.mark_terminal(&id));
            assert!(ledger.set_pinned(&id, true));
        } else if idx != 1 {
            assert!(ledger.mark_terminal(&id));
        }
    }

    assert_eq!(ledger.len(), 512);
    assert_eq!(evicted_ids.len(), 88);
    // Oldest evictable was idx == 2 ("t-0598"), NOT idx == 0 (pinned) or idx == 1 (active),
    // and NOT lexically smallest ("t-0001")!
    assert_eq!(evicted_ids[0], "t-0598");
    assert_eq!(evicted_ids[1], "t-0597");
    assert_eq!(ledger.lookup("t-0600"), ToolLookup::Present(&0));
    assert_eq!(ledger.lookup("t-0599"), ToolLookup::Present(&1));
    assert_eq!(ledger.lookup("t-0598"), ToolLookup::Tombstoned);
    assert_eq!(ledger.lookup("never-seen"), ToolLookup::Unknown);

    // Unpinning t-0600 makes it the oldest evictable terminal tool immediately.
    assert!(ledger.set_pinned("t-0600", false));
    let (victim, seq_val) = ledger.evict_oldest_terminal().expect("evict t-0600");
    assert_eq!(victim, "t-0600");
    assert_eq!(seq_val, 0);
    assert_eq!(ledger.lookup("t-0600"), ToolLookup::Tombstoned);

    // Active cap reached when all slots are active/pinned -> tombstones overflow id cleanly.
    let mut small = ToolLedger::with_tombstone_capacity(2, 4);
    assert_eq!(small.insert("a".into(), 1), ToolInsertOutcome::Inserted);
    assert_eq!(small.insert("b".into(), 2), ToolInsertOutcome::Inserted);
    assert_eq!(
        small.insert("c".into(), 3),
        ToolInsertOutcome::ActiveCapReached
    );
    assert_eq!(small.lookup("c"), ToolLookup::Tombstoned);
    assert_eq!(small.len(), 2);

    // Tombstone ring is strictly capped at tombstone_capacity (4,096 default).
    let mut ring = ToolLedger::new(1);
    for idx in 0..(TOOL_LEDGER_TOMBSTONE_CAPACITY + 128) {
        let id = format!("ring-{idx}");
        let _ = ring.insert(id.clone(), idx);
        ring.mark_terminal(&id);
    }
    assert_eq!(ring.tombstone_len(), TOOL_LEDGER_TOMBSTONE_CAPACITY);
}

#[test]
fn bounded_redacted_output_redacts_before_clipping_and_never_exceeds_cap() {
    // 60 KiB of secret tokens that expand on redaction past 64 KiB if not clipped after redacting.
    let mut raw = String::new();
    for i in 0..3_000 {
        raw.push_str(&format!("line {i}: token=secretval{i}\0\n"));
    }
    assert!(raw.len() > 60 * 1024);

    let safe = bounded_redacted_safe_text::<65_536>("toolOutput", &raw)
        .expect("redact-then-clip always fits SafeText<65536>");
    assert!(safe.as_str().len() <= 65_536);
    assert!(!safe.as_str().contains("secretval0"));
    assert!(!safe.as_str().contains('\0'));
    assert!(safe.as_str().contains("[redacted]"));

    // Secret straddling the cap boundary is redacted BEFORE clipping so no partial secret leaks.
    let boundary_secret = format!("{}sk-live-supersecret1234567890", "a".repeat(25));
    let clipped = bounded_redacted_output(&boundary_secret, 32);
    assert!(clipped.len() <= 32);
    assert!(!clipped.contains("supersecret"));
    assert!(!clipped.contains("sk-live"));

    // Tiny caps (0, 1, 2) never overflow cap even with multi-byte ellipsis.
    assert_eq!(bounded_redacted_output("hello", 0), "");
    assert!(bounded_redacted_output("hello", 2).len() <= 2);
}

#[test]
fn held_output_splits_over_capacity_events_and_control_egress_in_fifo_order() {
    use sage_acp_protocol::intent::ExternalId;

    let mut held = HeldOutput::default();
    // 20 control egress frames (exceeds per-batch control cap of 8) + 20 events.
    let events: Vec<AdapterEvent> = (0..20).map(|_| AdapterEvent::Absorbed).collect();
    let egress: Vec<crate::AdapterEgress> = (0..20)
        .map(|idx| {
            let req = ExternalId::new("permissionRequest", format!("perm-{idx}")).unwrap();
            crate::AdapterEgress::new(
                OutboundFrame::new(format!(r#"{{"id":{idx},"deny":true}}"#).into_bytes()).unwrap(),
                EgressToken::mandatory_deny(req, false),
            )
        })
        .collect();

    let first = held.split_batch(events, egress).expect("first split batch");
    assert_eq!(first.events().len(), 20);
    assert_eq!(first.egress().len(), 8);
    assert!(!held.is_empty());

    let mut all_egress_ids = Vec::new();
    for frame in first.egress() {
        let val: Value = serde_json::from_slice(frame.frame().payload()).unwrap();
        all_egress_ids.push(val["id"].as_u64().unwrap());
    }
    while let Some(next) = held.next_batch().expect("drain split batch") {
        assert!(next.egress().len() <= 8);
        for frame in next.egress() {
            let val: Value = serde_json::from_slice(frame.frame().payload()).unwrap();
            all_egress_ids.push(val["id"].as_u64().unwrap());
        }
    }
    assert!(held.is_empty());
    assert_eq!(all_egress_ids, (0..20).collect::<Vec<u64>>());
}
