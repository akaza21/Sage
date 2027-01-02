//! Black-box contract tests for protocol v3 additive types, zero-copy framing, and backwards compatibility.
//!
//! Contracts locked in:
//! 1. Zero-copy `iter_frame_parts` borrows directly from input JSON across UTF-8/48 KiB and near-8 MiB
//!    boundaries, computes exact `WireFrameBytes`, and `FramePartAssembler` releases oversized capacity on
//!    completion and error/reset (`#1412`, `#1384`).
//! 2. Legacy v3 JSON without new optional fields deserializes to exact defaults, and default-valued frames
//!    omit every new optional wire field (`#1383`, `#1386`, `#1396`, `#1399`–`#1402`, `#1415`–`#1419`).
//! 3. All additive v3 requests, responses, events, repeated-read keys, and `json_escaped_str_len`
//!    round-trip losslessly within configured frame caps.

use std::collections::HashSet;

use sage_acp_protocol::intent::PageCursor;
use sage_domain::{
    editor::{
        DocumentVersion, EditorBufferVersion, EditorDocument, EditorSaveResult, TextEncoding,
    },
    resource::ResourceRef,
};
use sage_host_protocol::{
    codec::{
        ASSEMBLER_RETAIN_CAPACITY_BYTES, CodecError, FramePartAssembler, WireFrameBytes,
        decode_frame_bytes, encode_frame, iter_frame_parts, iter_socket_frame_parts,
        split_frame_parts,
    },
    event::HostEvent,
    frame::{
        ClientCapabilities, FRAME_PART_PREFIX, HostCapabilities,
        MAX_SINGLE_FRAME_EDITOR_ENCODED_BYTES, MAX_UPLOAD_FRAME_BYTES, RpcLane,
        SOCKET_FRAME_PART_BYTES, WireFrame, exceeds_single_editor_frame, json_escaped_str_len,
    },
    json_patch::JsonPatch,
    rpc::{
        ArtifactOpResponse, EditorDocumentMeta, EditorSaveReceipt, HostRequest, HostResponse,
        HostRpcError, HostStatusResponse, MAX_REMOTE_WRITE_BATCH_BYTES, RepeatedReadKey,
        TerminalOpRequest, WorkspaceOpRequest,
    },
};
use uuid::Uuid;

#[test]
fn zero_copy_frame_parts_and_assembler_shrink_contract() {
    assert_eq!(
        iter_frame_parts("", 48).unwrap_err(),
        CodecError::EmptyFrame
    );
    assert_eq!(
        iter_frame_parts("{\"a\":1}", 5).unwrap_err(),
        CodecError::InvalidFramePart
    );

    let mut cases: Vec<WireFrame> = [
        1024,
        SOCKET_FRAME_PART_BYTES - 1,
        SOCKET_FRAME_PART_BYTES,
        SOCKET_FRAME_PART_BYTES + 1,
        512 * 1024,
    ]
    .into_iter()
    .map(|target| WireFrame::Event {
        event_log_id: Uuid::nil(),
        seq: 1,
        event: HostEvent::Toast {
            message: format!("{}🚀é", "a".repeat(target.saturating_sub(140))),
            is_error: false,
        },
    })
    .collect();
    cases.push(WireFrame::rpc_request(
        77,
        RpcLane::Data,
        HostRequest::StagePromptAttachment {
            upload_id: "big".into(),
            chunk_index: 0,
            total_chunks: 1,
            media_type: "image/png".into(),
            data: vec![0x5a; 5_500_000],
        },
    ));

    for frame in &cases {
        let json = encode_frame(frame).unwrap();
        let (base_start, base_end) = (json.as_ptr() as usize, json.as_ptr() as usize + json.len());
        let iter = iter_socket_frame_parts(&json).unwrap();
        let expected = iter.measure_wire_bytes(4);
        let legacy = split_frame_parts(&json).unwrap();

        let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        let mut completed = None;
        for (idx, part) in iter.enumerate() {
            let ptr = part.payload.as_ptr() as usize;
            assert!(ptr >= base_start && ptr + part.payload.len() <= base_end);
            let (hdr, hdr_len) = part.length_prefixed_header().unwrap();
            assert_eq!(
                u32::from_be_bytes(hdr[..4].try_into().unwrap()) as usize,
                part.wire_len()
            );
            assert_eq!(hdr_len, if part.prefix.is_some() { 6 } else { 4 });
            let mut wire = Vec::with_capacity(part.wire_len());
            if let Some(prefix) = part.prefix {
                wire.extend_from_slice(&prefix);
            }
            wire.extend_from_slice(part.payload.as_bytes());
            assert_eq!(wire, legacy[idx]);
            completed = asm.push_part_measured(&wire, 4).unwrap();
        }
        let (bytes, stats) = completed.expect("frame completes");
        assert_eq!(stats, expected);
        assert_eq!(stats.logical, json.len() as u64);
        assert_eq!(asm.take_received_stats(), expected);
        assert!(asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES);
        assert_eq!(
            &decode_frame_bytes(&bytes, MAX_UPLOAD_FRAME_BYTES).unwrap(),
            frame
        );
    }

    let mut asm = FramePartAssembler::new(180_000);
    let mut chunk = vec![FRAME_PART_PREFIX, b'M'];
    chunk.extend_from_slice(&vec![b'x'; 40_000]);
    for _ in 0..4 {
        assert_eq!(asm.push_part(&chunk).unwrap(), None);
    }
    assert!(asm.buffer_capacity() > ASSEMBLER_RETAIN_CAPACITY_BYTES);
    assert!(matches!(
        asm.push_part(&chunk),
        Err(CodecError::FrameTooLarge { .. })
    ));
    assert!(asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES && !asm.is_in_progress());
    let ping = encode_frame(&WireFrame::Ping { nonce: 9 }).unwrap();
    let (decoded, stats) = asm.push_part_measured(ping.as_bytes(), 4).unwrap().unwrap();
    assert_eq!(
        stats,
        WireFrameBytes {
            logical: ping.len() as u64,
            framed: ping.len() as u64 + 4,
            parts: 1
        }
    );
    assert_eq!(
        decode_frame_bytes(&decoded, 180_000).unwrap(),
        WireFrame::Ping { nonce: 9 }
    );
}

#[test]
fn legacy_v3_defaults_and_zero_overhead_omission_contract() {
    let client_caps: ClientCapabilities = serde_json::from_str("{}").unwrap();
    assert_eq!(client_caps, ClientCapabilities::default());
    let client_json = serde_json::to_string(&client_caps).unwrap();
    assert!(!client_json.contains("actionTrace") && !client_json.contains("compactEditorSave"));

    let host_caps: HostCapabilities = serde_json::from_str("{}").unwrap();
    assert_eq!(host_caps, HostCapabilities::default());
    let host_json = serde_json::to_string(&host_caps).unwrap();
    for flag in [
        "actionTrace",
        "chatArtifactSearch",
        "targetedThreadQueries",
        "compactEditorSave",
        "editorRangeSave",
        "chunkedEditorTransfer",
        "conditionalEditorOpen",
        "promptAttachmentBatch",
        "terminalWriteBatch",
        "pullRequestBodyPreview",
    ] {
        assert!(!host_json.contains(flag), "must omit default {flag}");
    }

    let req: WireFrame = serde_json::from_str(
        r#"{"type":"rpcRequest","req_id":1,"lane":"data","payload":{"method":"bootstrap"}}"#,
    )
    .unwrap();
    assert_eq!(
        req,
        WireFrame::rpc_request(1, RpcLane::Data, HostRequest::Bootstrap)
    );
    assert!(!encode_frame(&req).unwrap().contains("action_id"));

    let resp: WireFrame =
        serde_json::from_str(r#"{"type":"rpcResponse","req_id":1,"result":{"Ok":{"kind":"ack"}}}"#)
            .unwrap();
    assert_eq!(resp, WireFrame::rpc_response(1, Ok(HostResponse::Ack)));
    assert!(!encode_frame(&resp).unwrap().contains("trace_spans"));

    let evt: HostEvent =
        serde_json::from_str(r#"{"kind":"artifactsChanged","project_id":"p1","chat_id":"c1"}"#)
            .unwrap();
    assert!(!serde_json::to_string(&evt).unwrap().contains("artifact_id"));

    let open: WorkspaceOpRequest = serde_json::from_str(
        r#"{"op":"editorOpen","project_id":"p1","resource":{"rootId":"r1","relativePath":"a.rs"}}"#,
    )
    .unwrap();
    assert!(
        !serde_json::to_string(&open)
            .unwrap()
            .contains("known_version")
    );

    let blob: ArtifactOpResponse = serde_json::from_str(
        r#"{"op":"blobChunk","bytes":"AQID","total_bytes":3,"mime":"image/png","eof":true}"#,
    )
    .unwrap();
    assert!(
        !serde_json::to_string(&blob)
            .unwrap()
            .contains("version_tag")
    );

    let legacy_status = r#"{"hostId":"00000000-0000-0000-0000-000000000001","hostName":"box","os":"linux","arch":"x86_64","hostVersion":"1.0","daemonPid":9,"serverKind":"daemon","connectedClients":1,"activeTurns":0,"activePtys":0,"uptimeSecs":10,"idleExitSecs":600,"memoryBytes":1024}"#;
    let status: HostStatusResponse = serde_json::from_str(legacy_status).unwrap();
    assert_eq!(status.memory_sample_age_ms, None);
    assert!(
        !serde_json::to_string(&status)
            .unwrap()
            .contains("memorySampleAgeMs")
    );
}

#[test]
fn additive_v3_roundtrip_keys_and_escaped_length_contract() {
    let v = DocumentVersion {
        fingerprint: "fp1".into(),
        byte_len: 5,
        modified_at: Some(10),
    };
    let doc = EditorDocument {
        resource: ResourceRef {
            root_id: "r1".into(),
            relative_path: "a.rs".into(),
        },
        disk: v.clone(),
        base: v,
        buffer: EditorBufferVersion {
            fingerprint: "fp1".into(),
            byte_len: 5,
            revision: 3,
            content: "hello".into(),
        },
        line_ending: "\n".into(),
        encoding: TextEncoding::Utf8,
        dirty: false,
        conflict: None,
    };
    let receipt = EditorSaveReceipt::from_save_result(&EditorSaveResult {
        outcome: "saved".into(),
        document: doc.clone(),
    });
    assert_eq!(
        receipt
            .into_save_result("hello".into())
            .document
            .buffer
            .content,
        "hello"
    );
    let meta = EditorDocumentMeta::from_document(&doc, "sha1".into());
    assert_eq!(meta.into_document("hello".into()).buffer.revision, 3);

    // Table-driven canonical JSON wire round-trips covering all new v3 frames/variants.
    let wire_cases: &[(&str, usize)] = &[
        (
            r#"{"type":"rpcRequest","req_id":1,"lane":"data","payload":{"method":"listThreads","params":{"only":["t1","gone"],"cursor":{"updatedAt":99,"threadId":"t0"},"limit":128}},"action_id":77}"#,
            1_048_576,
        ),
        (
            r#"{"type":"rpcResponse","req_id":1,"result":{"Ok":{"kind":"threadList","data":{"threads":[{"projectId":"p1","projectName":"proj","threadId":"t1","title":"T","updatedAt":100,"pinned":true,"bindingId":null,"createdAt":50,"parentChatId":null}],"missingIds":["gone"],"eventSeq":12}}},"trace_spans":[{"stage":"sqlite_read","elapsedUs":45,"cpuUs":30,"logicalBytes":256,"wireBytes":260}]}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":2,"lane":"data","payload":{"method":"loadThreadMembersBatch","params":{"projects":[{"projectId":"p1","threadIds":["t1"]}]}}}"#,
            1_048_576,
        ),
        (
            r#"{"type":"rpcResponse","req_id":2,"result":{"Ok":{"kind":"threadMembersBatch","data":{"members":[],"missingThreadIds":["m1"]}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":3,"lane":"data","payload":{"method":"artifactOp","params":{"op":"searchChat","project_id":"p1","chat_id":"c1","query":"q","limit":32}}}"#,
            1_048_576,
        ),
        (
            r#"{"type":"rpcResponse","req_id":3,"result":{"Ok":{"kind":"artifactOp","data":{"op":"ids","ids":["a1"]}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":3,"result":{"Ok":{"kind":"artifactOp","data":{"op":"blobChunk","bytes":"cG5n","total_bytes":3,"mime":"image/png","eof":true,"version_tag":"sha"}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":4,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorOpen","project_id":"p1","resource":{"rootId":"r1","relativePath":"a.rs"},"known_version":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":4,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"editorUnchanged","disk":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10},"base":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10},"line_ending":"\n","encoding":"utf8"}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":4,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"editorDeleted","disk":{"fingerprint":"absent","byteLen":0,"modifiedAt":null}}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":5,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorSaveRanges","project_id":"p1","resource":{"rootId":"r1","relativePath":"a.rs"},"base":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10},"line_ending":"\n","encoding":"utf8","revision":4,"as_typed":false,"compact_receipt":true,"expected_text_fingerprint":"fp2","expected_text_byte_len":6,"edits":[{"start":5,"end":5,"text":"!"}]}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":5,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"editorSaveReceipt","outcome":"saved","resource":{"rootId":"r1","relativePath":"a.rs"},"disk":{"fingerprint":"fp2","byteLen":6,"modifiedAt":11},"base":{"fingerprint":"fp2","byteLen":6,"modifiedAt":11},"bufferFingerprint":"fp2","bufferByteLen":6,"bufferRevision":4,"lineEnding":"\n","encoding":"utf8"}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":6,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorOpenTransferBegin","project_id":"p1","resource":{"rootId":"r1","relativePath":"a.rs"}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":6,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"editorOpenTransferReady","transfer_id":"tx1","meta":{"resource":{"rootId":"r1","relativePath":"a.rs"},"disk":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10},"base":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10},"bufferFingerprint":"fp1","bufferByteLen":5,"bufferRevision":3,"lineEnding":"\n","encoding":"utf8","dirty":false,"contentByteLen":5,"contentSha256":"sha1"},"total_bytes":5,"sha256":"sha1","max_chunk_bytes":65536}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":6,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorOpenTransferChunk","transfer_id":"tx1","offset":0,"max_bytes":65536}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":6,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"editorTransferChunk","offset":0,"bytes":"aGk=","eof":true}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":7,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorSaveTransferBegin","project_id":"p1","resource":{"rootId":"r1","relativePath":"a.rs"},"base":{"fingerprint":"fp1","byteLen":5,"modifiedAt":10},"line_ending":"\n","encoding":"utf8","revision":5,"as_typed":false,"mode":"save","total_bytes":5,"sha256":"sha1"}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":7,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"editorSaveTransferAccepted","transfer_id":"tx2","max_chunk_bytes":65536}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":7,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorSaveTransferChunk","transfer_id":"tx2","offset":0,"bytes":"aGk="}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":7,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorSaveTransferCommit","transfer_id":"tx2","compact_receipt":true}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":7,"lane":"data","payload":{"method":"workspaceOp","params":{"op":"editorTransferCancel","transfer_id":"tx2"}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcResponse","req_id":8,"result":{"Ok":{"kind":"workspaceOp","data":{"op":"previewChunk","bytes":"c3Zn","total_bytes":3,"mime":"image/svg+xml","is_text":true,"eof":true,"version_tag":"3:1:0"}}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"rpcRequest","req_id":9,"lane":"data","payload":{"method":"gitOp","params":{"op":"pullRequests","actions":[{"do":"loadBodyPreview","urls":["https://github.com/o/r/pull/1"]}]}}}"#,
            MAX_UPLOAD_FRAME_BYTES,
        ),
        (
            r#"{"type":"event","event_log_id":"00000000-0000-0000-0000-000000000000","seq":2,"event":{"kind":"artifactsChanged","project_id":"p1","chat_id":"c1","artifact_id":"a7"}}"#,
            1_048_576,
        ),
        (
            r#"{"type":"rpcResponse","req_id":10,"result":{"Ok":{"kind":"hostStatus","data":{"hostId":"00000000-0000-0000-0000-000000000001","hostName":"box","os":"linux","arch":"x86_64","hostVersion":"1.0","daemonPid":9,"serverKind":"daemon","connectedClients":1,"activeTurns":0,"activePtys":0,"uptimeSecs":10,"idleExitSecs":600,"memoryBytes":1024,"memorySampleAgeMs":250}}}}"#,
            1_048_576,
        ),
    ];
    for &(wire, expected_cap) in wire_cases {
        let frame = decode_frame_bytes(wire.as_bytes(), expected_cap).unwrap();
        assert_eq!(frame.max_frame_bytes(), expected_cap);
        let reencoded = encode_frame(&frame).unwrap();
        assert_eq!(reencoded, wire);
    }

    let write_batch = WireFrame::rpc_request(
        11,
        RpcLane::Data,
        HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
            handle: 3,
            seq: 1,
            data: vec![b'A'; MAX_REMOTE_WRITE_BATCH_BYTES],
        }),
    );
    let encoded_batch = encode_frame(&write_batch).unwrap();
    assert_eq!(
        decode_frame_bytes(encoded_batch.as_bytes(), write_batch.max_frame_bytes()).unwrap(),
        write_batch
    );

    assert!(JsonPatch::empty().is_empty());
    assert!(HostRpcError::unsent_timeout().is_unsent_timeout());
    assert!(
        !HostRpcError::Timeout {
            message: "wire".into()
        }
        .is_unsent_timeout()
    );
    assert_eq!(
        HostRequest::ReadChanges {
            read: Box::new(HostRequest::Bootstrap),
            since: Some(3)
        }
        .method_name(),
        "bootstrap"
    );
    assert_eq!(
        HostRequest::LoadChatPage {
            project_id: "p".into(),
            chat_id: "c".into(),
            cursor: Some(PageCursor::new("cursor", "v1:1").unwrap()),
        }
        .repeated_read_key(),
        None
    );
    let keys: HashSet<_> = [
        HostRequest::Bootstrap.repeated_read_key().unwrap(),
        HostRequest::LoadChatPage {
            project_id: "p".into(),
            chat_id: "c".into(),
            cursor: None,
        }
        .repeated_read_key()
        .unwrap(),
    ]
    .into_iter()
    .collect();
    assert!(keys.contains(&RepeatedReadKey::Bootstrap) && keys.len() == 2);

    let all_ascii: String = (0u8..=0x7f).map(char::from).collect();
    for sample in [
        "",
        "plain",
        "\"\\\x08\t\n\x0c\r\x00\x1f",
        &all_ascii,
        "é🚀\u{2028}\u{2029}",
    ] {
        assert_eq!(
            json_escaped_str_len(sample),
            serde_json::to_string(sample).unwrap().len()
        );
    }
    let escape_heavy = "\"".repeat(MAX_SINGLE_FRAME_EDITOR_ENCODED_BYTES / 2);
    assert!(
        escape_heavy.len() < MAX_SINGLE_FRAME_EDITOR_ENCODED_BYTES
            && exceeds_single_editor_frame(&escape_heavy)
    );
    assert!(!exceeds_single_editor_frame("small text"));
}
