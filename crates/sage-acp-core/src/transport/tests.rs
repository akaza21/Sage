use std::{cell::Cell, collections::BTreeSet};
use tokio::io::AsyncWriteExt;

use sage_core::limits::LIMITS;

use super::{
    BoundedQueue, FrameError, FrameReader, QueueError, ReservedQueue, StructuralError,
    request_payload_digest, validate_structure,
};

async fn frame_from(parts: &[&[u8]]) -> Result<super::Frame, FrameError> {
    let (mut writer, reader) = tokio::io::duplex(2 * 1024 * 1024);
    for part in parts {
        writer.write_all(part).await.expect("write fixture bytes");
    }
    drop(writer);
    FrameReader::new(reader)
        .read_frame()
        .await?
        .ok_or(FrameError::PartialEof)
}

#[test]
fn command_catalog_raw_ceiling_preserves_other_array_limits() {
    use serde_json::{Value, json};
    runtime().block_on(async {
        for count in [600, 2048, 2049] {
            let commands: Vec<_> = (0..count)
                .map(|i| json!({"name":format!("cmd{i}"),"description":"Command"}))
                .collect();
            let acp = json!({"jsonrpc":"2.0","method":"session/update","params":{
                "sessionId":"session","update":{"sessionUpdate":"available_commands_update",
                "availableCommands":commands}}});
            let rpc = json!({"type":"response","command":"get_commands","success":true,
                "id":"commands","data":{"commands":commands}});
            for value in [acp, rpc] {
                let line = format!("{value}\n");
                let frame = frame_from(&[line.as_bytes()]).await.unwrap();
                let expected = if count <= 2048 { Ok(()) } else { Err(StructuralError::ArrayTooLarge) };
                assert_eq!(validate_structure(&frame), expected);
            }
        }
        let oversized = Value::Array(vec![Value::Null; 513]);
        for value in [
            json!({"type":"response","command":"get_state","success":true,"data":{"commands":oversized}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"update":{
                "sessionUpdate":"agent_message_chunk","availableCommands":oversized}}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"update":{
                "sessionUpdate":"available_commands_update","availableCommands":[{"aliases":oversized}]}}}),
            json!({"type":"response","command":"get_commands","success":true,"data":{
                "commands":[{"aliases":oversized}]}}),
        ] {
            let line = format!("{value}\n");
            let frame = frame_from(&[line.as_bytes()]).await.unwrap();
            assert_eq!(validate_structure(&frame), Err(StructuralError::ArrayTooLarge));
        }
    });
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestDigestVectors {
    method_utf8: String,
    vectors: Vec<RequestDigestVector>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestDigestVector {
    id: String,
    params_present: bool,
    params_token_utf8: String,
    sha256: String,
}

#[test]
fn exact_request_payload_digest_matches_every_frozen_vector() {
    let vectors: RequestDigestVectors = serde_json::from_str(include_str!(
        "../../../../src-tauri/testdata/acp/contracts/request-digest-vectors-v1.json"
    ))
    .unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut seen = BTreeSet::new();
            for vector in vectors.vectors {
                let json = if vector.params_present {
                    format!(
                        "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\",\"params\":{}}}",
                        vectors.method_utf8, vector.params_token_utf8
                    )
                } else {
                    format!(
                        "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\"}}",
                        vectors.method_utf8
                    )
                };
                let line = format!("{json}\n");
                let frame = frame_from(&[line.as_bytes()]).await.unwrap();
                validate_structure(&frame).unwrap();
                let actual = request_payload_digest(&frame)
                    .unwrap()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                assert_eq!(actual, vector.sha256, "{}", vector.id);
                assert!(seen.insert(actual), "digest alias for {}", vector.id);
            }
            assert_eq!(seen.len(), 12);

            let duplicate = frame_from(&[
                br#"{"method":"session/prompt","params":{"a":1,"\u0061":2}}"#,
                b"\n",
            ])
            .await
            .unwrap();
            assert_eq!(
                validate_structure(&duplicate),
                Err(StructuralError::DuplicateKey)
            );
        });
}

#[test]
fn fragmented_crlf_and_multiple_frames_are_preserved() {
    runtime().block_on(async {
        let (mut writer, reader) = tokio::io::duplex(256);
        writer.write_all(b"{\"json").await.unwrap();
        writer
            .write_all(b"rpc\":\"2.0\",\"id\":1}\r\n{\"jsonrpc\":\"2.0\",\"id\":2}\n")
            .await
            .unwrap();
        drop(writer);
        let mut reader = FrameReader::new(reader);
        let first = reader.read_frame().await.unwrap().unwrap();
        let second = reader.read_frame().await.unwrap().unwrap();
        assert_eq!(first.as_bytes(), br#"{"jsonrpc":"2.0","id":1}"#);
        assert_eq!(second.as_bytes(), br#"{"jsonrpc":"2.0","id":2}"#);
        assert!(reader.read_frame().await.unwrap().is_none());
    });
}

#[test]
fn frame_exact_limit_and_plus_one_are_distinct() {
    runtime().block_on(async {
        let limit = usize::try_from(LIMITS.wire.frame_bytes).unwrap();
        let mut exact = vec![b' '; limit];
        exact.extend_from_slice(b"\r\n");
        assert_eq!(frame_from(&[&exact]).await.unwrap().len(), limit);

        let mut over = vec![b' '; limit + 1];
        over.push(b'\n');
        let (mut writer, input) = tokio::io::duplex(limit + 2);
        writer.write_all(&over).await.unwrap();
        drop(writer);
        let mut reader = FrameReader::new(input);
        assert_eq!(reader.read_frame().await.err(), Some(FrameError::Oversize));
        assert!(reader.assembly_capacity() <= limit);
    });
}

#[test]
fn malformed_delimiters_nul_utf8_and_partial_eof_fail_closed() {
    runtime().block_on(async {
        assert_eq!(
            frame_from(&[b"{}\r "]).await.err(),
            Some(FrameError::UnexpectedDelimiter)
        );
        assert_eq!(frame_from(&[b"{\0}\n"]).await.err(), Some(FrameError::Nul));
        assert_eq!(
            frame_from(&[&[b'{', 0xff, b'}', b'\n']]).await.err(),
            Some(FrameError::InvalidUtf8)
        );
        assert_eq!(
            frame_from(&[b"{}"]).await.err(),
            Some(FrameError::PartialEof)
        );
    });
}

#[test]
fn structural_validator_rejects_duplicate_batch_and_bounded_fields() {
    runtime().block_on(async {
        let duplicate = frame_from(&[b"{\"id\":1,\"id\":2}\n"]).await.unwrap();
        assert_eq!(
            validate_structure(&duplicate),
            Err(StructuralError::DuplicateKey)
        );
        let batch = frame_from(&[b"[]\n"]).await.unwrap();
        assert_eq!(validate_structure(&batch), Err(StructuralError::Batch));

        let method = "m".repeat(usize::try_from(LIMITS.wire.method_bytes + 1).unwrap());
        let encoded = format!("{{\"method\":\"{method}\"}}\n");
        let method_frame = frame_from(&[encoded.as_bytes()]).await.unwrap();
        assert_eq!(
            validate_structure(&method_frame),
            Err(StructuralError::MethodTooLarge)
        );
        let nested_method = "m".repeat(usize::try_from(LIMITS.wire.method_bytes + 1).unwrap());
        let encoded = format!("{{\"params\":{{\"method\":\"{nested_method}\"}}}}\n");
        let nested_method_frame = frame_from(&[encoded.as_bytes()]).await.unwrap();
        assert_eq!(validate_structure(&nested_method_frame), Ok(()));

        let number = "1".repeat(usize::try_from(LIMITS.wire.numeric_token_bytes + 1).unwrap());
        let encoded = format!("{{\"id\":{number}}}\n");
        let number_frame = frame_from(&[encoded.as_bytes()]).await.unwrap();
        assert_eq!(
            validate_structure(&number_frame),
            Err(StructuralError::NumericTokenTooLarge)
        );
    });
}

#[test]
fn frozen_structural_boundaries_accept_exact_and_reject_plus_one() {
    runtime().block_on(async {
        async fn validate(json: String) -> Result<(), StructuralError> {
            let line = format!("{json}\n");
            let frame = frame_from(&[line.as_bytes()]).await.unwrap();
            validate_structure(&frame)
        }

        let nested = |depth: usize| format!("{}0{}", "{\"x\":".repeat(depth), "}".repeat(depth));
        assert_eq!(validate(nested(32)).await, Ok(()));
        assert_eq!(validate(nested(33)).await, Err(StructuralError::Depth));

        let object = |count: usize| {
            let members = (0..count)
                .map(|index| format!("\"k{index}\":0"))
                .collect::<Vec<_>>()
                .join(",");
            format!("{{{members}}}")
        };
        assert_eq!(validate(object(256)).await, Ok(()));
        assert_eq!(
            validate(object(257)).await,
            Err(StructuralError::ObjectTooLarge)
        );

        let array = |count: usize| format!("{{\"values\":[{}]}}", vec!["0"; count].join(","));
        assert_eq!(validate(array(512)).await, Ok(()));
        assert_eq!(
            validate(array(513)).await,
            Err(StructuralError::ArrayTooLarge)
        );
        let nodes = |count: usize| {
            let mut scalar_nodes = count.saturating_sub(256);
            let members = (0..256)
                .map(|index| {
                    let remaining_arrays = 256 - index;
                    let entries = scalar_nodes.div_ceil(remaining_arrays);
                    scalar_nodes -= entries;
                    format!("\"k{index}\":[{}]", vec!["0"; entries].join(","))
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("{{{members}}}")
        };
        assert_eq!(validate(nodes(16_384)).await, Ok(()));
        assert_eq!(validate(nodes(16_385)).await, Err(StructuralError::Nodes));

        let key = |bytes: usize| format!("{{\"{}\":0}}", "k".repeat(bytes));
        assert_eq!(validate(key(256)).await, Ok(()));
        assert_eq!(
            validate(key(257)).await,
            Err(StructuralError::DecodedKeyTooLarge)
        );

        let method = |bytes: usize| format!("{{\"method\":\"{}\"}}", "m".repeat(bytes));
        assert_eq!(validate(method(128)).await, Ok(()));
        assert_eq!(
            validate(method(129)).await,
            Err(StructuralError::MethodTooLarge)
        );

        let number = |bytes: usize| format!("{{\"id\":{}}}", "1".repeat(bytes));
        assert_eq!(validate(number(64)).await, Ok(()));
        assert_eq!(
            validate(number(65)).await,
            Err(StructuralError::NumericTokenTooLarge)
        );

        assert_eq!(
            validate("{}{}".to_owned()).await,
            Err(StructuralError::Syntax)
        );
    });
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn bounded_queue_reserves_before_push_and_releases_once() {
    let mut queue = BoundedQueue::new(2, 4);
    assert_eq!(queue.allocated_capacity(), 0);
    queue.try_push_with(2, || 1).unwrap();
    queue.try_push_with(2, || 2).unwrap();
    let builds = Cell::new(0);
    assert_eq!(
        queue.try_push_with(0, || {
            builds.set(builds.get() + 1);
            3
        }),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(builds.get(), 0);
    assert_eq!(queue.pop(), Some(1));
    assert_eq!(queue.retained_bytes(), 2);
    assert_eq!(queue.pop(), Some(2));
    assert_eq!(queue.retained_bytes(), 0);
    assert_eq!(queue.pop(), None);

    let mut byte_bounded = BoundedQueue::new(2, 4);
    byte_bounded.try_push_with(4, || 1).unwrap();
    let builds = Cell::new(0);
    assert_eq!(
        byte_bounded.try_push_with(1, || {
            builds.set(builds.get() + 1);
            2
        }),
        Err(QueueError::ByteCapacity)
    );
    assert_eq!(builds.get(), 0);
}

#[test]
fn saturated_data_cannot_consume_control_reserve() {
    let mut queue = ReservedQueue::new(4, 128, 1, 32).unwrap();
    assert_eq!(queue.allocated_capacities(), (0, 0));
    for value in 0..3 {
        queue.try_push_data_with(32, || value).unwrap();
    }
    let data_builds = Cell::new(0);
    assert_eq!(
        queue.try_push_data_with(1, || {
            data_builds.set(data_builds.get() + 1);
            3
        }),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(data_builds.get(), 0);
    queue.try_push_control_with(32, 10, || 99).unwrap();
    let control_builds = Cell::new(0);
    assert_eq!(
        queue.try_push_control_with(0, 0, || {
            control_builds.set(control_builds.get() + 1);
            100
        }),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(control_builds.get(), 0);
    assert_eq!(queue.data_usage(), (3, 96));
    assert_eq!(queue.control_usage(), (1, 32));
    assert_eq!(queue.pop(), Some(99));
    assert_eq!(queue.pop(), Some(0));
}

#[test]
fn ordinary_control_cannot_consume_the_reserved_control_slots() {
    let mut queue = ReservedQueue::new(8, 128, 4, 64)
        .unwrap()
        .with_control_reserve(2);
    queue.try_push_control_with(1, 0, || 1).unwrap();
    queue.try_push_control_with(1, 0, || 2).unwrap();
    assert_eq!(
        queue.try_push_control_with(1, 0, || 3),
        Err(QueueError::CountCapacity)
    );
    queue.try_push_reserved_control_with(1, 0, || 4).unwrap();
    queue.try_push_reserved_control_with(1, 0, || 5).unwrap();
    assert_eq!(
        queue.try_push_reserved_control_with(1, 0, || 6),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(queue.control_usage(), (4, 4));
    assert_eq!(queue.pop(), Some(1));
    assert_eq!(queue.try_push_reserved_control_with(1, 0, || 7), Ok(()));
    assert_eq!(queue.pop(), Some(2));
    queue.try_push_control_with(1, 0, || 8).unwrap();
    assert_eq!(queue.control_usage(), (4, 4));
}

#[test]
fn reserved_control_entries_do_not_block_ordinary_control_slots() {
    let mut queue = ReservedQueue::new(8, 128, 4, 64)
        .unwrap()
        .with_control_reserve(2);
    queue.try_push_reserved_control_with(1, 0, || 1).unwrap();
    queue.try_push_reserved_control_with(1, 0, || 2).unwrap();
    queue.try_push_control_with(1, 0, || 3).unwrap();
    queue.try_push_control_with(1, 0, || 4).unwrap();
    assert_eq!(
        queue.try_push_control_with(1, 0, || 5),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(queue.pop(), Some(1));
    assert_eq!(
        queue.try_push_control_with(1, 0, || 6),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(queue.pop(), Some(2));
    assert_eq!(
        queue.try_push_control_with(1, 0, || 7),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(queue.pop(), Some(3));
    queue.try_push_control_with(1, 0, || 8).unwrap();
}

#[test]
fn control_lane_is_earliest_deadline_then_fifo() {
    let mut queue = ReservedQueue::new(8, 1024, 4, 256).unwrap();
    queue.try_push_data_with(1, || "data").unwrap();
    queue.try_push_control_with(1, 20, || "late").unwrap();
    queue.try_push_control_with(1, 10, || "early-a").unwrap();
    queue.try_push_control_with(1, 10, || "early-b").unwrap();
    assert_eq!(queue.pop(), Some("early-a"));
    assert_eq!(queue.pop(), Some("early-b"));
    assert_eq!(queue.pop(), Some("late"));
    assert_eq!(queue.pop(), Some("data"));
}

#[test]
fn control_only_pop_preserves_data_and_updates_control_accounting() {
    let mut queue = ReservedQueue::new(4, 128, 2, 32).unwrap();
    queue.try_push_data_with(7, || "data").unwrap();
    queue.try_push_control_with(9, 20, || "control").unwrap();

    assert_eq!(queue.data_usage(), (1, 7));
    assert_eq!(queue.control_usage(), (1, 9));
    assert_eq!(queue.pop_control(), Some("control"));
    assert_eq!(queue.control_usage(), (0, 0));
    assert_eq!(queue.data_usage(), (1, 7));
    assert_eq!(queue.pop_control(), None);
    assert_eq!(queue.pop(), Some("data"));
}

#[test]
fn a_full_budget_prompt_queues_beside_a_full_data_lane() {
    use sage_core::limits::{PROMPT_EGRESS_RESERVE_BYTES, PROMPT_FRAME_BYTES};
    let mut queue = ReservedQueue::new(
        LIMITS.queues.egress_frames as usize,
        LIMITS.queues.egress_bytes as usize,
        LIMITS.queues.egress_control_frames_inside_total as usize,
        LIMITS.queues.egress_control_bytes_inside_total as usize,
    )
    .unwrap()
    .with_prompt_reserve(PROMPT_EGRESS_RESERVE_BYTES);
    let frame = LIMITS.wire.frame_bytes as usize + 1;
    let mut queued = 0;
    while queue.try_push_data_with(frame, || queued).is_ok() {
        queued += 1;
    }
    assert!(queued >= 1);
    let (_, data_bytes) = queue.data_usage();

    queue
        .try_push_prompt_with(PROMPT_FRAME_BYTES + 1, || usize::MAX)
        .unwrap();
    assert_eq!(queue.data_usage().1, data_bytes + PROMPT_FRAME_BYTES + 1);
    assert_eq!(
        queue.try_push_prompt_with(1, || 0),
        Err(QueueError::CountCapacity)
    );
    assert_eq!(
        queue.try_push_data_with(frame, || 0),
        Err(QueueError::ByteCapacity)
    );
    for value in 0..queued {
        assert_eq!(queue.pop(), Some(value));
    }
    assert_eq!(queue.pop(), Some(usize::MAX));
    assert_eq!(queue.data_usage(), (0, 0));
    queue
        .try_push_prompt_with(PROMPT_FRAME_BYTES + 1, || 1)
        .unwrap();
    assert_eq!(
        queue.try_push_prompt_with(PROMPT_EGRESS_RESERVE_BYTES + 1, || 2),
        Err(QueueError::CountCapacity)
    );
}

#[test]
fn a_queue_without_a_prompt_reserve_refuses_prompt_frames() {
    let mut queue = ReservedQueue::new(4, 128, 1, 32).unwrap();
    assert_eq!(
        queue.try_push_prompt_with(8, || 1),
        Err(QueueError::ByteCapacity)
    );
}

#[test]
fn diagnostic_wire_tag_extracts_methods_past_leading_fields_and_redacts_secrets_or_paths() {
    let tag = super::extract_wire_tag(br#"{"params":{"id":"x"},"method":"item/completed"}"#)
        .expect("method after params");
    assert_eq!(tag.as_str(), "item/completed");

    let pi_tag = super::extract_wire_tag(br#"{"type":"tool_execution_end"}"#).expect("pi type");
    assert_eq!(pi_tag.as_str(), "tool_execution_end");

    for unsafe_wire in [
        br#"{"method":"C:\\Users\\alice\\secret"}"#.as_slice(),
        br#"{"method":"/Users/alice/token"}"#.as_slice(),
        br#"{"method":"fetch?secret=sk-live-123"}"#.as_slice(),
        br#"{"method":"sk-live-secret-key"}"#.as_slice(),
        br#"{"method":"Bearer secret"}"#.as_slice(),
    ] {
        assert!(
            super::extract_wire_tag(unsafe_wire).is_none(),
            "unsafe tag leaked"
        );
    }

    let summary = super::FrameFailure::from_transport(FrameError::Oversize, Some(tag)).summary();
    assert!(
        summary.contains("protocol frame exceeded maximum byte limit"),
        "{summary}"
    );
    assert!(summary.contains("(method: item/completed)"), "{summary}");
}

#[test]
fn reply_lane_pops_after_control_before_data_and_reserves_error_slots() {
    use sage_core::limits::{
        ERROR_REPLY_MAX_BYTES, REPLY_ERROR_SLOTS, REPLY_ITEM_BYTES, REPLY_LANE_BYTES,
        REPLY_LANE_FRAMES,
    };

    let mut queue = ReservedQueue::new(
        LIMITS.queues.egress_frames as usize,
        LIMITS.queues.egress_bytes as usize,
        LIMITS.queues.egress_control_frames_inside_total as usize,
        LIMITS.queues.egress_control_bytes_inside_total as usize,
    )
    .unwrap()
    .with_reply_lane(
        REPLY_LANE_FRAMES,
        REPLY_LANE_BYTES,
        REPLY_ITEM_BYTES,
        REPLY_ERROR_SLOTS,
        ERROR_REPLY_MAX_BYTES,
    );

    // Queue data first, then two max-size replies, then fill all 32 reserved error slots.
    queue.try_push_data_with(64, || "data-1").unwrap();
    queue
        .try_push_reply_with(REPLY_ITEM_BYTES, || "reply-1")
        .unwrap();
    queue
        .try_push_reply_with(REPLY_ITEM_BYTES, || "reply-2")
        .unwrap();
    assert_eq!(
        queue.try_push_reply_with(REPLY_ITEM_BYTES, || "reply-overflow"),
        Err(QueueError::ByteCapacity)
    );
    assert_eq!(
        queue.try_push_reply_with(REPLY_ITEM_BYTES + 1, || "reply-too-large"),
        Err(QueueError::ReplyItemTooLarge)
    );
    assert_eq!(
        queue.try_push_reply_error_with(ERROR_REPLY_MAX_BYTES + 1, || "err-too-large"),
        Err(QueueError::ReplyItemTooLarge)
    );
    for _ in 0..REPLY_ERROR_SLOTS {
        queue
            .try_push_reply_error_with(ERROR_REPLY_MAX_BYTES, || "err-reply")
            .unwrap();
    }
    assert_eq!(
        queue.try_push_reply_error_with(128, || "err-33"),
        Err(QueueError::CountCapacity)
    );
    // Queue control last: must still pop first ahead of replies and data.
    queue.try_push_control_with(64, 0, || "cancel").unwrap();

    assert_eq!(queue.pop(), Some("cancel"));
    assert_eq!(queue.pop(), Some("reply-1"));
    assert_eq!(queue.pop(), Some("reply-2"));
    for _ in 0..REPLY_ERROR_SLOTS {
        assert_eq!(queue.pop(), Some("err-reply"));
    }
    assert_eq!(queue.pop(), Some("data-1"));
    assert_eq!(queue.pop(), None);
    assert_eq!(queue.reply_usage(), (0, 0));
}
