//! Black-box contract tests for `sage-host-protocol` framing, JSON validation, and route guards.
//!
//! Contracts locked in:
//! 1. Length-prefix validation rejects empty and oversized frames before allocation while admitting bounded upload frames.
//! 2. Adversarial JSON frames (depth 33, >1,048,576 nodes, duplicate keys, NUL bytes, truncated EOF, non-object root) fail closed.
//! 3. Frames >48 KiB split on UTF-8 boundaries into `\x1e`-prefixed parts and reassemble within `max_bytes`.
//! 4. `SshTarget` and `RouteKind` reject option prefixes, shell metacharacters, loopback WSS, and plaintext ws://.
//! 5. A repeated read carries only what changed, and applying it gives the new answer exactly.

use sage_host_protocol::{
    codec::{
        CodecError, FramePartAssembler, MAX_JSON_DEPTH, MAX_JSON_NODES, decode_frame_bytes,
        decode_length_prefixed_header, encode_length_prefixed, split_frame_parts,
    },
    event::{HostEvent, SequencedHostEvent},
    frame::{
        FRAME_PART_PREFIX, MAX_RPC_FRAME_BYTES, MAX_UPLOAD_FRAME_BYTES, RpcLane,
        SOCKET_FRAME_PART_BYTES, WireFrame,
    },
    id::{HostId, HostInstanceId, RemoteOsKind, RemotePath},
    json_patch::JsonPatch,
    route::{RouteKind, SshTarget},
    rpc::{
        GitOpResponse, HostRequest, HostResponse, SessionOpResponse, WireRewoundPicture,
        WorkspaceOpRequest,
    },
};
use serde_json::json;
use uuid::Uuid;

#[test]
fn length_prefix_and_upload_limit_contract() {
    assert_eq!(
        decode_length_prefixed_header(0u32.to_be_bytes(), MAX_RPC_FRAME_BYTES),
        Err(CodecError::EmptyFrame)
    );
    assert_eq!(
        decode_length_prefixed_header(
            ((MAX_RPC_FRAME_BYTES + 1) as u32).to_be_bytes(),
            MAX_RPC_FRAME_BYTES
        ),
        Err(CodecError::FrameTooLarge {
            len: MAX_RPC_FRAME_BYTES + 1,
            max_bytes: MAX_RPC_FRAME_BYTES,
        })
    );
    let ping = WireFrame::Ping { nonce: 42 };
    let encoded = encode_length_prefixed(&ping).expect("encode ping");
    let len = decode_length_prefixed_header(encoded[..4].try_into().unwrap(), MAX_RPC_FRAME_BYTES)
        .expect("valid header");
    assert_eq!(
        decode_frame_bytes(&encoded[4..4 + len], MAX_RPC_FRAME_BYTES).expect("decode ping"),
        ping
    );

    let upload = WireFrame::RpcRequest {
        req_id: 1,
        lane: RpcLane::Data,
        payload: HostRequest::StagePromptAttachment {
            upload_id: "up-1".into(),
            chunk_index: 0,
            total_chunks: 1,
            media_type: "image/png".into(),
            data: vec![7u8; MAX_RPC_FRAME_BYTES],
        },
    };
    assert!(
        encode_length_prefixed(&upload)
            .expect("4 MiB upload cap")
            .len()
            > MAX_RPC_FRAME_BYTES
    );
    assert_eq!(upload.max_frame_bytes(), MAX_UPLOAD_FRAME_BYTES);

    let answer = |json| WireFrame::RpcResponse {
        req_id: 1,
        result: Ok(HostResponse::GitOp(GitOpResponse::Value { json })),
    };
    let row = serde_json::json!({"oid": "a", "parents": ["b"], "refs": [], "time": 1});
    let long_graph = answer(vec![row; 10_000].into());
    let sent = encode_length_prefixed(&long_graph).unwrap();
    let read = decode_frame_bytes(&sent[4..], MAX_UPLOAD_FRAME_BYTES).unwrap();
    assert_eq!(read, long_graph);
    let too_many = answer(vec![1; MAX_JSON_NODES].into());
    assert!(matches!(
        encode_length_prefixed(&too_many),
        Err(CodecError::FrameTooLarge { .. })
    ));

    let four_mib = 4 * 1024 * 1024;
    for frame in [
        WireFrame::RpcRequest {
            req_id: 1,
            lane: RpcLane::Data,
            payload: HostRequest::WorkspaceOp(WorkspaceOpRequest::UndoReplace {
                project_id: "p".into(),
                file: serde_json::json!({ "before": "\"text\"\n".repeat(four_mib / 7) }),
            }),
        },
        WireFrame::RpcResponse {
            req_id: 1,
            result: Ok(HostResponse::SessionOp(SessionOpResponse::SentTurn {
                access_mode: None,
                pictures: vec![WireRewoundPicture {
                    media_type: "image/png".into(),
                    bytes: vec![7; four_mib],
                }],
            })),
        },
    ] {
        encode_length_prefixed(&frame).expect("4 MiB of text or picture fits");
    }
}

#[test]
fn adversarial_json_frames_fail_closed() {
    let deep_33 = format!("{}{}{}", "{\"a\":".repeat(33), "1", "}".repeat(33));
    let many_nodes = format!(
        "{{\"type\":\"ping\",\"nonce\":1,\"arr\":[{}]}}",
        vec!["1"; MAX_JSON_NODES].join(",")
    );
    let cases: &[(&str, &[u8], CodecError)] = &[
        (
            "depth 33",
            deep_33.as_bytes(),
            CodecError::DepthExceeded {
                max_depth: MAX_JSON_DEPTH,
            },
        ),
        (
            "node cap exceeded",
            many_nodes.as_bytes(),
            CodecError::NodeLimitExceeded {
                max_nodes: MAX_JSON_NODES,
            },
        ),
        (
            "duplicate key",
            br#"{"type":"ping","nonce":1,"nonce":2}"#,
            CodecError::DuplicateKey,
        ),
        (
            "raw NUL byte",
            b"{\"type\":\"ping\",\"nonce\":1\0}",
            CodecError::NulByte,
        ),
        (
            "truncated EOF",
            br#"{"type":"ping","nonce":"#,
            CodecError::Truncated,
        ),
        (
            "batch array root",
            br#"[{"type":"ping","nonce":1}]"#,
            CodecError::RootNotObject,
        ),
        (
            "trailing garbage",
            br#"{"type":"ping","nonce":1} trailing"#,
            CodecError::InvalidJson,
        ),
    ];
    for (name, bytes, expected) in cases {
        let actual = decode_frame_bytes(bytes, MAX_UPLOAD_FRAME_BYTES).unwrap_err();
        assert_eq!(&actual, expected, "case {name} failed");
    }

    let ok_32 = format!("{}{}{}", "{\"a\":".repeat(32), "1", "}".repeat(32));
    assert!(
        sage_host_protocol::codec::validate_json_structure(ok_32.as_bytes(), MAX_RPC_FRAME_BYTES)
            .is_ok()
    );
}

#[test]
fn utf8_48k_chunking_and_reassembly_contract() {
    let text = "é🚀".repeat(20_000);
    let frame = WireFrame::Event {
        event_log_id: Uuid::new_v4(),
        seq: 7,
        event: HostEvent::Toast {
            message: text,
            is_error: false,
        },
    };
    let json = serde_json::to_string(&frame).expect("serialize");
    assert!(json.len() > SOCKET_FRAME_PART_BYTES);

    let parts = split_frame_parts(&json).expect("split parts");
    assert!(parts.len() >= 2);
    for part in &parts {
        assert_eq!(part[0], FRAME_PART_PREFIX);
        assert!(part.len() <= SOCKET_FRAME_PART_BYTES);
        assert!(std::str::from_utf8(part).is_ok());
    }

    let mut assembler = FramePartAssembler::new(MAX_RPC_FRAME_BYTES);
    let mut completed = None;
    for part in &parts {
        completed = assembler.push_part(part).expect("push part");
    }
    let decoded = decode_frame_bytes(&completed.expect("reassembled"), MAX_RPC_FRAME_BYTES)
        .expect("decode reassembled");
    assert_eq!(decoded, frame);

    let mut small_cap = FramePartAssembler::new(1024);
    assert!(matches!(
        small_cap.push_part(&parts[0]),
        Err(CodecError::FrameTooLarge { .. })
    ));
}

#[test]
fn ssh_target_and_route_validation_contract() {
    for bad_host in [
        "",
        "-oProxyCommand=calc",
        "host;rm -rf /",
        "user\nHost *",
        "$(whoami)",
        "host with space",
    ] {
        assert!(
            SshTarget::new(None, bad_host, None, None, None).is_err(),
            "host {bad_host:?} must be rejected"
        );
    }
    for bad_url in [
        "ws://box.tailnet.ts.net/sage/v1/ws",
        "http://box.tailnet.ts.net",
        "wss://127.0.0.1:8080/sage/v1/ws",
        "wss://localhost/sage/v1/ws",
        "wss://user:pass@box.tailnet.ts.net/sage/v1/ws",
    ] {
        assert!(
            RouteKind::TailscaleServeWss {
                url: bad_url.into()
            }
            .validate()
            .is_err(),
            "url {bad_url:?} must be rejected"
        );
    }

    let host_id = HostId::Remote(HostInstanceId::new());
    assert!(host_id.is_remote());
    let path = RemotePath::new("/home/dev/repo").unwrap();
    assert_eq!(path.basename(RemoteOsKind::Linux), "repo");
    assert_eq!(
        path.join_display(RemoteOsKind::Linux, "src/main.rs")
            .unwrap()
            .as_str(),
        "/home/dev/repo/src/main.rs"
    );
    let _seq = SequencedHostEvent {
        event_log_id: Uuid::new_v4(),
        seq: 1,
        event: HostEvent::Resync,
    };
}

#[test]
fn a_repeated_read_sends_only_what_changed() {
    let long = "a long finished answer ".repeat(400);
    let turn = |id: u32, text: &str| json!({ "id": id, "items": [{ "text": text }], "open": true });
    let page = json!({ "title": "Chat", "turns": [turn(2, "Hel"), turn(1, &long)], "next": null });
    for (what, now) in [
        ("nothing", page.clone()),
        (
            "streamed text",
            json!({ "title": "Chat", "turns": [turn(2, "Hello"), turn(1, &long)], "next": null }),
        ),
        (
            "a new turn",
            json!({ "title": "Chat", "turns": [turn(3, "Hi"), turn(2, "Hel"), turn(1, &long)], "next": null }),
        ),
        (
            "the oldest turn left",
            json!({ "title": "Chat", "turns": [turn(3, "Hi"), turn(2, "Hel!")], "next": "c" }),
        ),
        (
            "a field left",
            json!({ "title": "Other", "turns": [turn(1, &long)] }),
        ),
        (
            "a new field",
            json!({ "title": "Chat", "turns": [{ "id": 2, "items": [], "done": 1 }, turn(1, &long)], "next": null }),
        ),
    ] {
        let patch = JsonPatch::between(&page, &now);
        let wire = serde_json::to_string(&patch).unwrap();
        assert!(wire.len() < 300, "{what}: {wire}");
        let mut held = page.clone();
        let read: JsonPatch = serde_json::from_str(&wire).unwrap();
        read.apply(&mut held).unwrap();
        assert_eq!(held, now, "{what}");
        assert!(
            what == "nothing" || patch.apply(&mut json!({})).is_err(),
            "{what}"
        );
    }
    let old_caps: sage_host_protocol::frame::HostCapabilities = serde_json::from_str("{}").unwrap();
    assert!(!old_caps.artifact_search);
}
