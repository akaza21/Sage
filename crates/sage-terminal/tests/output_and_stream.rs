use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::Engine;
use sage_terminal::{
    CreateRequest, HandleWire, MAX_PUSH_QUEUE, OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES,
    OUTPUT_PAGE_BYTES, PUSH_COALESCE_WINDOW, ReadResponse, TerminalError, TerminalEventSink,
    TerminalOutputBuffer, TerminalOutputPage, TerminalOutputPushEvent, TerminalRevision,
    parse_decimal, run_push_pipeline,
};

#[derive(Default)]
struct RecordingSink {
    outputs: Mutex<Vec<TerminalOutputPushEvent>>,
}

impl TerminalEventSink for RecordingSink {
    fn emit_output(&self, event: TerminalOutputPushEvent) {
        self.outputs.lock().unwrap().push(event);
    }
}

#[test]
fn bounded_output_ring_enforces_byte_line_chunk_caps_and_paged_cursors() {
    let buffer = TerminalOutputBuffer::new();
    assert_eq!(
        buffer.append(&vec![b'x'; OUTPUT_CHUNK_BYTES + 1]),
        Err(TerminalError::Backend)
    );
    assert_eq!(buffer.page(1), Err(TerminalError::InvalidInput));

    for _ in 0..(OUTPUT_BYTES / OUTPUT_CHUNK_BYTES) {
        buffer.append(&vec![b'x'; OUTPUT_CHUNK_BYTES]).unwrap();
    }
    let page0 = buffer.page(0).unwrap();
    assert!(!page0.truncated);
    assert_eq!(page0.truncations, 0);
    assert_eq!(page0.bytes.len(), OUTPUT_PAGE_BYTES);
    assert_eq!(page0.next_cursor, OUTPUT_PAGE_BYTES as u64);

    buffer.append(b"y").unwrap();
    let overflow = buffer.page(0).unwrap();
    assert!(overflow.truncated);
    assert_eq!(overflow.truncations, 1);
    assert_eq!(overflow.next_cursor, 1 + OUTPUT_PAGE_BYTES as u64);

    for _ in 0..OUTPUT_LINES {
        buffer.append(b"z\n").unwrap();
    }
    let after_lines = buffer.page(0).unwrap();
    assert!(after_lines.truncations > overflow.truncations);
    let mut cursor = after_lines.truncations;
    let mut newline_count = 0usize;
    loop {
        let page = buffer.page(cursor).unwrap();
        newline_count += page.bytes.iter().filter(|&&b| b == b'\n').count();
        if page.next_cursor == cursor {
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(newline_count, OUTPUT_LINES - 1);
}

#[tokio::test]
async fn push_stream_coalesces_bursts_preserves_cursors_and_emits_exit() {
    let buffer = TerminalOutputBuffer::new();
    let sink = Arc::new(RecordingSink::default());
    let handle = HandleWire {
        session_id: uuid::Uuid::new_v4().to_string(),
        revision: "1".into(),
    }
    .parse()
    .unwrap();
    assert_eq!(handle.revision, TerminalRevision::new(1));

    let worker = tokio::spawn(run_push_pipeline(
        handle,
        buffer.clone(),
        PUSH_COALESCE_WINDOW,
        MAX_PUSH_QUEUE,
        Arc::clone(&sink) as Arc<dyn TerminalEventSink>,
    ));

    buffer.append(b"hello ").unwrap();
    buffer.append(b"world!").unwrap();
    tokio::time::sleep(Duration::from_millis(35)).await;
    buffer.append(b" tail").unwrap();
    buffer.mark_exited();
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .expect("push pipeline exits cleanly")
        .unwrap();

    let events = sink.outputs.lock().unwrap().clone();
    assert!(!events.is_empty());
    let mut expected_cursor = 0u64;
    let mut reassembled = Vec::new();
    for event in &events {
        assert_eq!(event.cursor, expected_cursor.to_string());
        expected_cursor = event.next_cursor.parse().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&event.bytes_base64)
            .unwrap();
        reassembled.extend_from_slice(&bytes);
    }
    assert_eq!(reassembled, b"hello world! tail");
    assert!(events.len() <= 2, "burst should coalesce: {events:?}");

    // Zero-coalesce race reproducer: final chunk appended right before mark_exited()
    // must never be dropped before the stream stops.
    for round in 0..20 {
        let buf = TerminalOutputBuffer::new();
        let out = Arc::new(RecordingSink::default());
        let w = tokio::spawn(run_push_pipeline(
            handle,
            buf.clone(),
            Duration::ZERO,
            MAX_PUSH_QUEUE,
            Arc::clone(&out) as Arc<dyn TerminalEventSink>,
        ));
        tokio::task::yield_now().await;
        let payload = format!("final-chunk-{round}");
        buf.append(payload.as_bytes()).unwrap();
        buf.mark_exited();
        tokio::time::timeout(Duration::from_secs(2), w)
            .await
            .expect("zero-coalesce pipeline exits")
            .unwrap();
        let combined: Vec<u8> = out
            .outputs
            .lock()
            .unwrap()
            .iter()
            .flat_map(|e| {
                base64::engine::general_purpose::STANDARD
                    .decode(&e.bytes_base64)
                    .unwrap()
            })
            .collect();
        assert_eq!(
            combined,
            payload.as_bytes(),
            "round {round} dropped final output"
        );
    }
}

#[test]
fn wire_requests_reject_unknown_fields_noncanonical_ids_and_fit_reply_limit() {
    let base = serde_json::json!({
        "scope": { "projectId": "project-1", "projectGeneration": "0", "chatId": "chat-1" },
        "columns": 80,
        "rows": 24
    });
    for field in ["shell", "argv", "cwd", "environment", "pid"] {
        let mut bad = base.clone();
        bad[field] = serde_json::json!("injected");
        assert!(serde_json::from_value::<CreateRequest>(bad).is_err());
    }
    let omitted: CreateRequest = serde_json::from_value(serde_json::json!({
        "scope": { "projectId": "project-1", "projectGeneration": "0" },
        "columns": 80,
        "rows": 24
    }))
    .unwrap();
    assert_eq!(omitted.scope.parse().unwrap().chat, None);

    let empty_chat: CreateRequest = serde_json::from_value(serde_json::json!({
        "scope": { "projectId": "project-1", "projectGeneration": "0", "chatId": "" },
        "columns": 80,
        "rows": 24
    }))
    .unwrap();
    assert!(empty_chat.scope.parse().is_err());

    assert!(parse_decimal("01").is_err());
    assert!(parse_decimal("18446744073709551616").is_err());
    assert!(
        HandleWire {
            session_id: uuid::Uuid::new_v4().to_string().to_uppercase(),
            revision: "1".into(),
        }
        .parse()
        .is_err()
    );
    assert!(
        HandleWire {
            session_id: uuid::Uuid::new_v4().to_string(),
            revision: "0".into(),
        }
        .parse()
        .is_err()
    );

    let reply = ReadResponse::from_page(TerminalOutputPage {
        bytes: vec![0xff; OUTPUT_PAGE_BYTES],
        next_cursor: u64::MAX,
        truncations: u64::MAX,
        truncated: true,
        exited: false,
    });
    assert!(serde_json::to_vec(&reply).unwrap().len() <= 65_536);
}
