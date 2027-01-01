//! Black-box contract tests for remote wire-turbo protocol v3 foundations (`perf/remote-wire-turbo`).
//!
//! Contracts locked in:
//! 1. Capability & event backwards compatibility: legacy v3 `{}` JSON decodes new capabilities and
//!    `ProjectionChanged` fields as defaults, default structs omit every additive wire key,
//!    `WireCodecConfig::negotiate` gates deflate strictly to WSS, and `ChatStreamDelta` round-trips
//!    and merges contiguously within `MAX_STREAM_DELTA_BYTES`.
//! 2. Binary & deflate round-trip + shrink/skip policy: table-driven round-trip across binary
//!    `TerminalData`/`TunnelData` (both WSS and zero-copy 21-byte SSH/IPC headers), single-part
//!    `0x03` and 48 KiB multipart `0x04`/`0x05` deflated JSON, `< 512 B` bypass, incompressible
//!    media skip list, and strict wire-byte savings gate.
//! 3. Security & adversarial fail-closed bounds: spoofed `8 MiB` length header, deflate bombs
//!    exceeding declared length and `MAX_UPLOAD_FRAME_BYTES`, `2 MiB` inflated `Ping` rejected by
//!    `MAX_RPC_FRAME_BYTES`, trailing smuggled bytes, truncated/lone multipart, interleaved
//!    Text+Binary multipart with oversized buffer shrink, and unnegotiated capability rejection.

use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use sage_host_protocol::{
    codec::{
        ASSEMBLER_RETAIN_CAPACITY_BYTES, CodecError, FramePartAssembler, decode_frame_bytes,
        encode_frame,
    },
    event::{ChatStreamDelta, ChatStreamDeltaKind, HostEvent, MAX_STREAM_DELTA_BYTES},
    frame::{
        ClientCapabilities, FRAME_PART_PREFIX, HostCapabilities, MAX_RPC_FRAME_BYTES,
        MAX_UPLOAD_FRAME_BYTES, RpcLane, SOCKET_FRAME_PART_BYTES, WireFrame,
    },
    rpc::{ArtifactOpResponse, HostRequest, HostResponse, WorkspaceOpResponse},
    wire_turbo::{
        BIN_TAG_DEFLATE_JSON, BIN_TAG_DEFLATE_PART_FIN, BIN_TAG_DEFLATE_PART_MID,
        BIN_TAG_TERMINAL_DATA, BIN_TAG_TUNNEL_DATA, BINARY_STREAM_HEADER_BYTES, DEFLATE_MIN_BYTES,
        DeflatedWireFrame, WireCodecConfig, as_binary_stream_frame,
        binary_stream_length_prefixed_header, decode_deflated_json_frame,
        encode_binary_terminal_data, encode_binary_tunnel_data, is_compressible_frame,
        push_stream_packet, push_ws_binary_frame, push_ws_text_frame, try_compress_json_for_wire,
    },
};
use uuid::Uuid;

fn raw_deflate(input: &[u8]) -> Vec<u8> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(input).unwrap();
    enc.finish().unwrap()
}

fn deflate_frame(tag: u8, declared_len: u32, deflate_body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + deflate_body.len());
    out.push(tag);
    out.extend_from_slice(&declared_len.to_be_bytes());
    out.extend_from_slice(deflate_body);
    out
}

fn lcg_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            (x >> 33) as u8
        })
        .collect()
}

#[test]
fn capability_event_backwards_compat_and_stream_delta_contract() {
    let c_caps: ClientCapabilities = serde_json::from_str("{}").unwrap();
    let h_caps: HostCapabilities = serde_json::from_str("{}").unwrap();
    assert_eq!(c_caps, ClientCapabilities::default());
    assert_eq!(h_caps, HostCapabilities::default());
    for wire in [
        serde_json::to_string(&c_caps).unwrap(),
        serde_json::to_string(&h_caps).unwrap(),
    ] {
        for key in ["frameCompression", "binaryStreamFrames", "chatStreamDelta"] {
            assert!(!wire.contains(key), "default caps must omit {key}");
        }
    }

    let c_on = ClientCapabilities {
        frame_parts_48k: true,
        frame_compression: true,
        binary_stream_frames: true,
        chat_stream_delta: true,
        ..ClientCapabilities::default()
    };
    let h_on = HostCapabilities {
        frame_parts_48k: true,
        frame_compression: true,
        binary_stream_frames: true,
        chat_stream_delta: true,
        ..HostCapabilities::default()
    };
    assert_eq!(
        serde_json::from_str::<ClientCapabilities>(&serde_json::to_string(&c_on).unwrap()).unwrap(),
        c_on
    );
    assert_eq!(
        serde_json::from_str::<HostCapabilities>(&serde_json::to_string(&h_on).unwrap()).unwrap(),
        h_on
    );
    assert_eq!(
        WireCodecConfig::handshake(true),
        WireCodecConfig {
            allow_48k_parts: true,
            allow_deflate: false,
            allow_binary_streams: false,
        }
    );
    assert!(WireCodecConfig::negotiate(c_on, h_on, true).allow_deflate);
    assert!(!WireCodecConfig::negotiate(c_on, h_on, false).allow_deflate);
    assert!(WireCodecConfig::negotiate(c_on, h_on, false).allow_binary_streams);
    assert!(!WireCodecConfig::negotiate(c_caps, h_on, true).allow_binary_streams);

    // Legacy ProjectionChanged omits additive fields when default.
    let legacy_json = r#"{"kind":"projectionChanged","project_id":"p1","chat_id":"c1"}"#;
    let decoded: HostEvent = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(decoded, HostEvent::projection_changed("p1", "c1"));
    assert_eq!(serde_json::to_string(&decoded).unwrap(), legacy_json);

    let delta_proj = HostEvent::ProjectionChanged {
        project_id: "p1".into(),
        chat_id: "c1".into(),
        projection_revision: Some(12),
        text_delta_only: true,
    };
    assert_eq!(
        serde_json::from_str::<HostEvent>(&serde_json::to_string(&delta_proj).unwrap()).unwrap(),
        delta_proj
    );

    // ChatStreamDelta round-trips inside WireFrame::Event with zero duplicate `kind` key collision.
    let mut d1 = ChatStreamDelta {
        project_id: "p1".into(),
        chat_id: "c1".into(),
        turn_id: "t1".into(),
        item_id: "i1".into(),
        delta_kind: ChatStreamDeltaKind::AssistantText,
        base_revision: 1,
        item_revision: 2,
        projection_revision: 10,
        base_byte_len: Some(5),
        delta_text: "hello ".into(),
    };
    let ev_frame = WireFrame::Event {
        event_log_id: Uuid::nil(),
        seq: 0,
        event: HostEvent::ChatStreamDelta(d1.clone()),
    };
    let encoded = encode_frame(&ev_frame).unwrap();
    assert_eq!(
        decode_frame_bytes(encoded.as_bytes(), MAX_RPC_FRAME_BYTES).unwrap(),
        ev_frame
    );

    let d2 = ChatStreamDelta {
        base_revision: 2,
        item_revision: 3,
        projection_revision: 11,
        base_byte_len: Some(11),
        delta_text: "world".into(),
        ..d1.clone()
    };
    assert!(d1.try_merge(&d2));
    assert_eq!(d1.delta_text, "hello world");
    assert_eq!(
        (d1.base_revision, d1.item_revision, d1.projection_revision),
        (1, 3, 11)
    );
    assert!(!d1.try_merge(&ChatStreamDelta {
        base_revision: 99,
        ..d2.clone()
    }));
    assert!(!d1.try_merge(&ChatStreamDelta {
        base_revision: 3,
        item_revision: 4,
        projection_revision: 12,
        base_byte_len: Some(16),
        delta_text: "x".repeat(MAX_STREAM_DELTA_BYTES),
        ..d1.clone()
    }));
}

#[test]
fn binary_and_deflate_roundtrip_shrink_and_skip_policy_contract() {
    let wss_cfg = WireCodecConfig {
        allow_48k_parts: true,
        allow_deflate: true,
        allow_binary_streams: true,
    };
    let ssh_cfg = WireCodecConfig {
        allow_48k_parts: true,
        allow_deflate: false,
        allow_binary_streams: true,
    };
    let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);

    // Table-driven binary stream round-trip (WSS + SSH zero-copy 21-byte header).
    let all_bytes: Vec<u8> = (0u8..=255).collect();
    let binary_cases = [
        WireFrame::TerminalData {
            handle: 1,
            stream_seq: 0,
            chunk: vec![],
        },
        WireFrame::TerminalData {
            handle: 2,
            stream_seq: 7,
            chunk: vec![0x1b],
        },
        WireFrame::TerminalData {
            handle: 3,
            stream_seq: 9,
            chunk: all_bytes.clone(),
        },
        WireFrame::TerminalData {
            handle: 4,
            stream_seq: 10,
            chunk: vec![0xab; 65_536],
        },
        WireFrame::TunnelData {
            tunnel_id: 5,
            stream_seq: 0,
            chunk: vec![],
        },
        WireFrame::TunnelData {
            tunnel_id: 6,
            stream_seq: 42,
            chunk: lcg_bytes(16_384, 7),
        },
    ];
    for frame in &binary_cases {
        let (tag, id, seq, chunk) = as_binary_stream_frame(frame).unwrap();
        let bin = if tag == BIN_TAG_TERMINAL_DATA {
            encode_binary_terminal_data(id, seq, chunk).unwrap()
        } else {
            assert_eq!(tag, BIN_TAG_TUNNEL_DATA);
            encode_binary_tunnel_data(id, seq, chunk).unwrap()
        };
        assert_eq!(bin.len(), BINARY_STREAM_HEADER_BYTES + chunk.len());
        let (got_ws, ws_stats) = push_ws_binary_frame(&mut asm, &bin, wss_cfg)
            .unwrap()
            .unwrap();
        assert_eq!(&got_ws, frame);
        assert_eq!(ws_stats.logical, chunk.len() as u64);
        assert_eq!(
            ws_stats.framed,
            (BINARY_STREAM_HEADER_BYTES + chunk.len()) as u64
        );

        let hdr21 = binary_stream_length_prefixed_header(tag, id, seq, chunk.len()).unwrap();
        assert_eq!(
            u32::from_be_bytes(hdr21[..4].try_into().unwrap()) as usize,
            bin.len()
        );
        assert_eq!(&hdr21[4..21], &bin[..17]);
        let (got_ssh, ssh_stats) = push_stream_packet(&mut asm, &bin, 4, ssh_cfg)
            .unwrap()
            .unwrap();
        assert_eq!(&got_ssh, frame);
        assert_eq!(ssh_stats.framed, (4 + bin.len()) as u64);
        if chunk.len() >= 16_384 {
            assert!(bin.len() * 100 < encode_frame(frame).unwrap().len() * 80);
        }
    }

    // Single-part 0x03 deflated JSON (>= 512 B) shrinks >50% and round-trips.
    let single_frame = WireFrame::Event {
        event_log_id: Uuid::nil(),
        seq: 1,
        event: HostEvent::Toast {
            message: "repeated-json-text-".repeat(200),
            is_error: false,
        },
    };
    let single_json = encode_frame(&single_frame).unwrap();
    assert!(single_json.len() >= DEFLATE_MIN_BYTES && is_compressible_frame(&single_frame));
    let DeflatedWireFrame::Single(single_bin) =
        try_compress_json_for_wire(&single_json, true, wss_cfg)
            .unwrap()
            .expect("must compress")
    else {
        panic!("expected single-part 0x03");
    };
    assert_eq!(single_bin[0], BIN_TAG_DEFLATE_JSON);
    assert!(single_bin.len() * 2 < single_json.len());
    let (decoded, stats) = push_ws_binary_frame(&mut asm, &single_bin, wss_cfg)
        .unwrap()
        .unwrap();
    assert_eq!(decoded, single_frame);
    assert_eq!(
        (stats.logical, stats.framed, stats.parts),
        (single_json.len() as u64, single_bin.len() as u64, 1)
    );

    // Real 48 KiB multipart deflate (0x04 mid + 0x05 fin): high-entropy prefix (~65 KiB compressed)
    // + compressible tail produces compressed > 49,152 B while shrinking >50% vs JSON.
    let mixed_b64: String = lcg_bytes(88_000, 99)
        .into_iter()
        .map(|b| {
            const ALPH: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            char::from(ALPH[(b & 63) as usize])
        })
        .collect();
    let multi_frame = WireFrame::Event {
        event_log_id: Uuid::nil(),
        seq: 2,
        event: HostEvent::Toast {
            message: format!("{mixed_b64}{}", "compress-me-".repeat(16_000)),
            is_error: false,
        },
    };
    let multi_json = encode_frame(&multi_frame).unwrap();
    let deflated_multi = try_compress_json_for_wire(&multi_json, true, wss_cfg)
        .unwrap()
        .expect("expected multipart deflate");
    assert!(matches!(
        deflated_multi,
        DeflatedWireFrame::Multipart { .. }
    ));
    let expected_stats = deflated_multi.measure_wire_bytes(multi_json.len(), 0);
    assert!(expected_stats.parts >= 2 && expected_stats.framed < expected_stats.logical);
    let mut completed = None;
    for part in deflated_multi.iter_parts() {
        assert!(part.wire_len() <= SOCKET_FRAME_PART_BYTES);
        let mut wire = Vec::with_capacity(part.wire_len());
        if let Some(tag) = part.prefix {
            wire.push(tag);
        }
        wire.extend_from_slice(part.payload);
        completed = push_ws_binary_frame(&mut asm, &wire, wss_cfg).unwrap();
    }
    let (decoded_multi, multi_stats) = completed.expect("multipart completes");
    assert_eq!(decoded_multi, multi_frame);
    assert_eq!(multi_stats, expected_stats);
    assert!(asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES);

    // Small (< 512 B) frames bypass compression; incompressible skip-list & shrink gate return None.
    let tiny = encode_frame(&WireFrame::Ping { nonce: 1 }).unwrap();
    assert!(tiny.len() < DEFLATE_MIN_BYTES);
    assert!(
        try_compress_json_for_wire(&tiny, true, wss_cfg)
            .unwrap()
            .is_none()
    );

    let skip_frames = [
        WireFrame::rpc_request(
            1,
            RpcLane::Data,
            HostRequest::StagePromptAttachment {
                upload_id: "u1".into(),
                chunk_index: 0,
                total_chunks: 1,
                media_type: "image/png".into(),
                data: vec![0u8; 2048],
            },
        ),
        WireFrame::rpc_response(
            2,
            Ok(HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk {
                bytes: vec![0u8; 2048],
                total_bytes: 2048,
                mime: "image/PNG; charset=binary".into(),
                eof: true,
                version_tag: None,
            })),
        ),
        WireFrame::rpc_response(
            3,
            Ok(HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk {
                bytes: vec![0u8; 2048],
                total_bytes: 2048,
                mime: "video/mp4".into(),
                eof: true,
                version_tag: None,
            })),
        ),
        WireFrame::rpc_response(
            4,
            Ok(HostResponse::WorkspaceOp(
                WorkspaceOpResponse::PreviewChunk {
                    bytes: vec![0u8; 2048],
                    total_bytes: 2048,
                    mime: "application/octet-stream".into(),
                    is_text: false,
                    eof: true,
                    version_tag: None,
                },
            )),
        ),
        WireFrame::TerminalData {
            handle: 1,
            stream_seq: 1,
            chunk: vec![b'a'; 2048],
        },
        WireFrame::TunnelData {
            tunnel_id: 1,
            stream_seq: 1,
            chunk: vec![b'a'; 2048],
        },
    ];
    for frame in &skip_frames {
        assert!(!is_compressible_frame(frame));
        let json = encode_frame(frame).unwrap();
        assert!(
            try_compress_json_for_wire(&json, is_compressible_frame(frame), wss_cfg)
                .unwrap()
                .is_none()
        );
    }
    for ok_mime in ["image/svg+xml", "text/plain", "application/json"] {
        let f = WireFrame::rpc_response(
            5,
            Ok(HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk {
                bytes: b"<svg/>".to_vec(),
                total_bytes: 6,
                mime: ok_mime.into(),
                eof: true,
                version_tag: None,
            })),
        );
        assert!(
            is_compressible_frame(&f),
            "{ok_mime} must remain compressible"
        );
    }
    // High-entropy UTF-8 payload (>= 512 B) where deflate + 5 B header >= json.len() fails shrink gate.
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    let uncompressible: String = (0u32..180)
        .map(|i| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let v = (x >> 16) as u32;
            let cp = match i % 4 {
                0 => {
                    let c = 0x23 + (v % 90);
                    if c == 0x5c { 0x5d } else { c }
                }
                1 => 0x80 + (v % 0x77f),
                2 => 0x800 + (v % 0xc000),
                _ => 0x1_0000 + (v % 0xe_0000),
            };
            char::from_u32(cp).unwrap_or('é')
        })
        .collect();
    let noisy_json = encode_frame(&WireFrame::Event {
        event_log_id: Uuid::from_u128(0x1234_5678_9abc_def0_fedc_ba98_7654_3210),
        seq: 3,
        event: HostEvent::Toast {
            message: uncompressible,
            is_error: false,
        },
    })
    .unwrap();
    assert!(noisy_json.len() >= DEFLATE_MIN_BYTES);
    assert!(
        try_compress_json_for_wire(&noisy_json, true, wss_cfg)
            .unwrap()
            .is_none()
    );
}

#[test]
fn adversarial_zip_bomb_malformed_and_unnegotiated_fail_closed_contract() {
    let all_on = WireCodecConfig {
        allow_48k_parts: true,
        allow_deflate: true,
        allow_binary_streams: true,
    };
    let legacy = WireCodecConfig::handshake(true);
    let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);

    let small_valid = raw_deflate(br#"{"type":"ping","nonce":1}"#);
    let mut trailing = small_valid.clone();
    trailing.push(0x00);
    let bomb_64k = raw_deflate(&vec![b'0'; 65_536]);
    let bomb_10m = raw_deflate(&vec![b'0'; 10 * 1024 * 1024]);
    let mut bloated_ping = br#"{"type":"ping","nonce":1"#.to_vec();
    bloated_ping.resize(2 * 1024 * 1024 - 1, b' ');
    bloated_ping.push(b'}');
    let bloated_ping_deflate = raw_deflate(&bloated_ping);

    type AdversarialCase = (
        &'static str,
        Vec<u8>,
        WireCodecConfig,
        fn(&CodecError) -> bool,
    );
    let cases: [AdversarialCase; 11] = [
        (
            "spoofed 8 MiB header on tiny deflate payload",
            deflate_frame(
                BIN_TAG_DEFLATE_JSON,
                MAX_UPLOAD_FRAME_BYTES as u32,
                &small_valid,
            ),
            all_on,
            |e| matches!(e, CodecError::InvalidCompressedFrame),
        ),
        (
            "zero declared uncompressed length",
            deflate_frame(BIN_TAG_DEFLATE_JSON, 0, &small_valid),
            all_on,
            |e| matches!(e, CodecError::EmptyFrame),
        ),
        (
            "declared length exceeds MAX_UPLOAD_FRAME_BYTES",
            deflate_frame(
                BIN_TAG_DEFLATE_JSON,
                (MAX_UPLOAD_FRAME_BYTES + 1) as u32,
                &small_valid,
            ),
            all_on,
            |e| matches!(e, CodecError::FrameTooLarge { .. }),
        ),
        (
            "deflate bomb exceeds declared length",
            deflate_frame(BIN_TAG_DEFLATE_JSON, 1024, &bomb_64k),
            all_on,
            |e| {
                matches!(
                    e,
                    CodecError::FrameTooLarge {
                        max_bytes: 1024,
                        ..
                    }
                )
            },
        ),
        (
            "deflate bomb exceeds MAX_UPLOAD_FRAME_BYTES",
            deflate_frame(
                BIN_TAG_DEFLATE_JSON,
                MAX_UPLOAD_FRAME_BYTES as u32,
                &bomb_10m,
            ),
            all_on,
            |e| matches!(e, CodecError::FrameTooLarge { .. }),
        ),
        (
            "2 MiB inflated Ping rejected against MAX_RPC_FRAME_BYTES",
            deflate_frame(
                BIN_TAG_DEFLATE_JSON,
                bloated_ping.len() as u32,
                &bloated_ping_deflate,
            ),
            all_on,
            |e| {
                matches!(
                    e,
                    CodecError::FrameTooLarge {
                        max_bytes: MAX_RPC_FRAME_BYTES,
                        ..
                    }
                )
            },
        ),
        (
            "trailing smuggled byte after valid deflate stream",
            deflate_frame(BIN_TAG_DEFLATE_JSON, 25, &trailing),
            all_on,
            |e| matches!(e, CodecError::InvalidCompressedFrame),
        ),
        (
            "lone 0x05 final deflate part without prior 0x04",
            vec![BIN_TAG_DEFLATE_PART_FIN, 0, 0, 0, 1, 0],
            all_on,
            |e| matches!(e, CodecError::InvalidFramePart),
        ),
        (
            "unnegotiated binary stream rejected",
            encode_binary_terminal_data(1, 1, b"hi").unwrap(),
            legacy,
            |e| matches!(e, CodecError::InvalidFramePart),
        ),
        (
            "unnegotiated deflate frame rejected",
            deflate_frame(BIN_TAG_DEFLATE_JSON, 25, &small_valid),
            legacy,
            |e| matches!(e, CodecError::InvalidFramePart),
        ),
        (
            "truncated binary stream header (< 17 bytes)",
            vec![BIN_TAG_TERMINAL_DATA; 12],
            all_on,
            |e| matches!(e, CodecError::InvalidFramePart),
        ),
    ];

    for (label, wire, cfg, check) in cases {
        let err = push_ws_binary_frame(&mut asm, &wire, cfg)
            .expect_err(&format!("expected failure for {label}"));
        assert!(check(&err), "unexpected error for {label}: {err:?}");
        assert!(!asm.is_in_progress(), "assembler left dirty after {label}");
    }
    assert!(matches!(
        decode_deflated_json_frame(&[0, 0, 0, 1], MAX_UPLOAD_FRAME_BYTES),
        Err(CodecError::InvalidCompressedFrame)
    ));

    // Interleaved Deflate MID -> Text resets & shrinks oversized buffer; JSON MID -> Binary too.
    let big_mid = [vec![BIN_TAG_DEFLATE_PART_MID], vec![0xaa; 80_000]].concat();
    assert!(
        push_ws_binary_frame(&mut asm, &big_mid, all_on)
            .unwrap()
            .is_none()
    );
    assert!(asm.is_in_progress() && asm.buffer_capacity() > ASSEMBLER_RETAIN_CAPACITY_BYTES);
    assert_eq!(
        push_ws_text_frame(&mut asm, r#"{"type":"ping","nonce":1}"#).unwrap_err(),
        CodecError::InvalidFramePart
    );
    assert!(!asm.is_in_progress() && asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES);

    let json_mid = format!("{}M{}", char::from(FRAME_PART_PREFIX), "x".repeat(80_000));
    assert!(push_ws_text_frame(&mut asm, &json_mid).unwrap().is_none());
    assert!(asm.is_in_progress() && asm.buffer_capacity() > ASSEMBLER_RETAIN_CAPACITY_BYTES);
    let bin_term = encode_binary_terminal_data(1, 1, b"x").unwrap();
    assert_eq!(
        push_ws_binary_frame(&mut asm, &bin_term, all_on).unwrap_err(),
        CodecError::InvalidFramePart
    );
    assert!(!asm.is_in_progress() && asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES);
    assert_eq!(
        push_ws_text_frame(&mut asm, "\x01smuggled").unwrap_err(),
        CodecError::InvalidFramePart
    );

    // Stream packet path rejects unnegotiated turbo tags and recovers cleanly on valid Ping.
    assert_eq!(
        push_stream_packet(&mut asm, &bin_term, 4, legacy).unwrap_err(),
        CodecError::InvalidFramePart
    );
    let ping = encode_frame(&WireFrame::Ping { nonce: 77 }).unwrap();
    let (recovered, _) = push_stream_packet(&mut asm, ping.as_bytes(), 4, all_on)
        .unwrap()
        .unwrap();
    assert_eq!(recovered, WireFrame::Ping { nonce: 77 });
}
