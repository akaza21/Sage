use tokio::io::AsyncWriteExt;

use super::*;
use crate::transport::envelope::{
    EnvelopeId, EnvelopeKind, EnvelopeReason, EnvelopeSpec, scan_envelope,
};

fn decode_all_envelopes(
    spec: EnvelopeSpec,
    raw: &[u8],
    chunk_size: usize,
) -> Result<(Vec<Vec<u8>>, Vec<ScannedEnvelope>), FrameError> {
    let mut decoder = IncrementalFrameDecoder::with_envelope_spec(spec);
    let mut frames = Vec::new();
    let mut envelopes = Vec::new();
    for chunk in raw.chunks(chunk_size) {
        let mut frame = decoder.push_chunk(chunk)?;
        loop {
            if let Some(env) = decoder.take_unadmittable() {
                envelopes.push(env);
            }
            if let Some(frame) = frame {
                frames.push(frame.as_bytes().to_vec());
            }
            assert!(decoder.capacities().0 <= frame_limit());
            assert!(decoder.capacities().1 <= READ_CHUNK_BYTES);
            if !decoder.has_pending_input() {
                break;
            }
            frame = decoder.drain_pending()?;
        }
    }
    if let Some(frame) = decoder.finish()? {
        frames.push(frame.as_bytes().to_vec());
    }
    if let Some(env) = decoder.take_unadmittable() {
        envelopes.push(env);
    }
    Ok((frames, envelopes))
}

#[test]
fn async_reader_delegates_fragmented_multi_frame_state_to_decoder() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (mut writer, input) = tokio::io::duplex(128);
            writer.write_all(b"fir").await.unwrap();
            writer.write_all(b"st\r\nsecond\n").await.unwrap();
            drop(writer);
            let mut reader = FrameReader::new(input);
            assert_eq!(
                reader.read_frame().await.unwrap().unwrap().as_bytes(),
                b"first"
            );
            assert_eq!(
                reader.read_frame().await.unwrap().unwrap().as_bytes(),
                b"second"
            );
            assert!(reader.read_frame().await.unwrap().is_none());
            assert!(reader.assembly_capacity() <= frame_limit());
        });
}

#[test]
fn split_crlf_and_multiple_frames_use_bounded_drain_without_loss() {
    let mut decoder = IncrementalFrameDecoder::new();
    assert!(decoder.push_chunk(b"one\r").unwrap().is_none());
    let first = decoder.push_chunk(b"\ntwo\nthree\n").unwrap().unwrap();
    assert_eq!(first.as_bytes(), b"one");
    assert!(decoder.has_pending_input());
    assert_eq!(
        decoder.push_chunk(b"not-consumed").err(),
        Some(FrameError::InputPending)
    );
    let second = decoder.drain_pending().unwrap().unwrap();
    let third = decoder.drain_pending().unwrap().unwrap();
    assert_eq!(second.as_bytes(), b"two");
    assert_eq!(third.as_bytes(), b"three");
    assert!(decoder.drain_pending().unwrap().is_none());
    assert!(!decoder.has_pending_input());
}

#[test]
fn exact_frame_boundary_succeeds_and_malformed_oversize_resyncs_to_newline() {
    let limit = frame_limit();
    let mut decoder = IncrementalFrameDecoder::new();
    for chunk in vec![b'x'; limit].chunks(READ_CHUNK_BYTES) {
        assert!(decoder.push_chunk(chunk).unwrap().is_none());
    }
    let frame = decoder.push_chunk(b"\n").unwrap().unwrap();
    assert_eq!(frame.len(), limit);

    for chunk in vec![b'x'; limit].chunks(READ_CHUNK_BYTES) {
        assert!(decoder.push_chunk(chunk).unwrap().is_none());
    }
    assert_eq!(
        decoder.push_chunk(b"y-still-same-line\nok\n").err(),
        Some(FrameError::Oversize)
    );
    // Resync discards "-still-same-line\n" and parses "ok\n" cleanly.
    assert_eq!(decoder.drain_pending().unwrap().unwrap().as_bytes(), b"ok");
    assert!(!decoder.has_pending_input());
}

#[test]
fn nul_utf8_and_unexpected_cr_reset_only_the_current_frame() {
    for (malformed, error) in [
        (&b"bad\0ok\n"[..], FrameError::Nul),
        (
            &[0xff, b'\n', b'o', b'k', b'\n'][..],
            FrameError::InvalidUtf8,
        ),
        (&b"bad\rXok\n"[..], FrameError::UnexpectedDelimiter),
    ] {
        let mut decoder = IncrementalFrameDecoder::new();
        assert_eq!(decoder.push_chunk(malformed).err(), Some(error));
        assert_eq!(decoder.drain_pending().unwrap().unwrap().as_bytes(), b"ok");
        decoder.reset();
        assert_eq!(
            decoder.push_chunk(b"fresh\n").unwrap().unwrap().as_bytes(),
            b"fresh"
        );
    }
}

#[test]
fn explicit_eof_rejects_partial_frames_and_then_is_terminal() {
    let mut decoder = IncrementalFrameDecoder::new();
    decoder.push_chunk(b"partial").unwrap();
    assert_eq!(decoder.finish().err(), Some(FrameError::PartialEof));
    assert!(decoder.finish().unwrap().is_none());
    assert_eq!(
        decoder.push_chunk(b"late\n").err(),
        Some(FrameError::AfterEof)
    );
    decoder.reset();
    assert_eq!(
        decoder.push_chunk(b"fresh\n").unwrap().unwrap().as_bytes(),
        b"fresh"
    );
}

#[test]
fn chunk_and_internal_capacities_are_mechanically_bounded() {
    let mut decoder = IncrementalFrameDecoder::new();
    assert_eq!(
        decoder.push_chunk(&vec![b'x'; READ_CHUNK_BYTES + 1]).err(),
        Some(FrameError::ChunkCapacity)
    );
    decoder.push_chunk(&vec![b'x'; READ_CHUNK_BYTES]).unwrap();
    let (assembly, pending) = decoder.capacities();
    assert!(assembly <= frame_limit());
    assert!(pending <= READ_CHUNK_BYTES);
}

#[test]
fn envelope_scanner_classifies_requests_responses_notifications_and_preserves_order() {
    let pad = "x".repeat(frame_limit());
    let raw = format!(
        "{{\"id\":7,\"method\":\"fs/write_text_file\",\"params\":\"{pad}\"}}\n\
         {{\"id\":\"req-8\",\"method\":\"session/request_permission\",\"params\":\"{pad}\"}}\n\
         {{\"id\":9,\"result\":\"{pad}\"}}\n\
         {{\"method\":\"session/update\",\"params\":\"{pad}\"}}\n\
         next\n"
    );
    let (frames, envelopes) =
        decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), READ_CHUNK_BYTES).unwrap();
    assert_eq!(frames, vec![b"next".to_vec()]);
    assert_eq!(envelopes.len(), 4);
    assert_eq!(envelopes[0].kind, EnvelopeKind::Request);
    assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(7)));
    assert_eq!(
        envelopes[0].method.map(|m| m.as_str().to_owned()),
        Some("fs/write_text_file".to_owned())
    );
    assert_eq!(envelopes[1].kind, EnvelopeKind::Request);
    assert_eq!(
        envelopes[1].id.as_ref().and_then(EnvelopeId::as_str),
        Some("req-8")
    );
    assert_eq!(envelopes[2].kind, EnvelopeKind::Response);
    assert_eq!(envelopes[2].id, Some(EnvelopeId::Num(9)));
    assert_eq!(envelopes[3].kind, EnvelopeKind::Notification);
    assert_eq!(
        envelopes[3].method.map(|m| m.as_str().to_owned()),
        Some("session/update".to_owned())
    );
}

#[test]
fn envelope_scanner_captures_id_and_method_past_4kib_and_after_params() {
    let pad = "x".repeat(frame_limit());
    let raw = format!(
        "{{\"params\":\"{pad}\",\"id\":42,\"method\":\"session/request_permission\"}}\n\
         {{\"params\":\"{pad}\",\"result\":true,\"\\u0069d\":99}}\r\n"
    );
    let (_, envelopes) =
        decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), READ_CHUNK_BYTES).unwrap();
    assert_eq!(envelopes.len(), 2);
    assert_eq!(envelopes[0].kind, EnvelopeKind::Request);
    assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(42)));
    assert_eq!(
        envelopes[0].method.map(|m| m.as_str().to_owned()),
        Some("session/request_permission".to_owned())
    );
    assert_eq!(envelopes[1].kind, EnvelopeKind::Response);
    assert_eq!(envelopes[1].id, Some(EnvelopeId::Num(99)));
}

#[test]
fn envelope_scanner_never_mistakes_request_for_response_and_rejects_smuggling() {
    let pad = "x".repeat(frame_limit());
    // Request with id+method (in either field order) is always Request, never Response.
    for (prefix, suffix) in [
        (
            r#"{"id":7,"method":"item/requestApproval","params":""#,
            r#""}"#,
        ),
        (r#"{"id":7,"params":""#, r#"","method":"x"}"#),
    ] {
        let raw = format!("{prefix}{pad}{suffix}\n");
        let (_, envelopes) =
            decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), READ_CHUNK_BYTES).unwrap();
        assert_eq!(envelopes[0].kind, EnvelopeKind::Request);
    }
    // Nested or near-miss method keys stay Response.
    for prefix in [
        r#"{"id":7,"result":{"method":"x"},"text":""#,
        r#"{"id":7,"methods":"x","result":""#,
        r#"{"id":7,"metho":"x","result":""#,
        r#"{"id":7,"me\thod":"x","result":""#,
    ] {
        let raw = format!("{prefix}{pad}\"}}\n");
        let (_, envelopes) =
            decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), READ_CHUNK_BYTES).unwrap();
        assert_eq!(envelopes[0].kind, EnvelopeKind::Response, "{prefix}");
        assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(7)));
    }
    // Anti-smuggling: missing id+method, duplicate id, null id, both result+error -> Oversize.
    for prefix in [
        r#"{"result":""#,
        r#"{"id":7,"id":8,"result":""#,
        r#"{"id":null,"result":""#,
        r#"{"id":7,"result":"ok","error":""#,
        r#"{"method":"a","method":"b","params":""#,
    ] {
        let raw = format!("{prefix}{pad}\"}}\n");
        assert_eq!(
            decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), READ_CHUNK_BYTES).err(),
            Some(FrameError::Oversize),
            "{prefix}"
        );
    }
}

#[test]
fn envelope_scanner_handles_utf16_surrogate_pairs_and_rejects_lone_surrogates() {
    let pad = "x".repeat(frame_limit());
    let valid_emoji = format!("{{\"id\":7,\"result\":\"\\uD83D\\uDE00{pad}\"}}\n");
    let (_, envelopes) = decode_all_envelopes(
        EnvelopeSpec::JSON_RPC,
        valid_emoji.as_bytes(),
        READ_CHUNK_BYTES,
    )
    .unwrap();
    assert_eq!(envelopes[0].kind, EnvelopeKind::Response);
    assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(7)));

    for bad in [
        format!("{{\"id\":7,\"result\":\"\\uD83D{pad}\"}}\n"),
        format!("{{\"id\":7,\"result\":\"\\uDE00{pad}\"}}\n"),
        format!("{{\"id\":7,\"result\":\"\\uD83D\\u0041{pad}\"}}\n"),
        format!("{{\"id\":7,\"result\":\"\\uD83D\\n{pad}\"}}\n"),
        format!("{{\"id\":7,\"result\":\"{pad}\\uD83D\"}}\n"),
    ] {
        assert_eq!(
            decode_all_envelopes(EnvelopeSpec::JSON_RPC, bad.as_bytes(), READ_CHUNK_BYTES).err(),
            Some(FrameError::Oversize),
            "lone surrogate must fail closed"
        );
    }
}

#[test]
fn envelope_scanner_validates_split_utf8_across_every_chunk_offset() {
    // 2-byte (é), 3-byte (中), 4-byte (😀) UTF-8 sequences split across chunk boundaries.
    let prefix = "{\"id\":5,\"result\":\"é中😀";
    let pad = "a".repeat(frame_limit());
    let raw = format!("{prefix}{pad}é中😀\"}}\n");
    for chunk_size in [1, 2, 3, 5, 7, 13] {
        let (_, envelopes) =
            decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), chunk_size).unwrap();
        assert_eq!(envelopes.len(), 1);
        assert_eq!(envelopes[0].kind, EnvelopeKind::Response);
        assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(5)));
    }
}

#[test]
fn envelope_scanner_handles_depth_200_opaque_and_64mib_line_in_constant_memory() {
    // Depth 200 enters opaque mode past 128 and still recovers id and method cleanly.
    let deep = format!(
        "{{\"params\":{}\"{}\"{},\"id\":11,\"method\":\"deep/req\"}}\n",
        "[".repeat(200),
        "x".repeat(frame_limit()),
        "]".repeat(200)
    );
    let (_, envelopes) =
        decode_all_envelopes(EnvelopeSpec::JSON_RPC, deep.as_bytes(), READ_CHUNK_BYTES).unwrap();
    assert_eq!(envelopes.len(), 1);
    assert_eq!(envelopes[0].kind, EnvelopeKind::Request);
    assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(11)));
    assert!(envelopes[0].dense_depth_exceeded);

    // 64 MiB line streams in O(1) memory without growing assembly beyond frame_limit().
    let mut decoder = IncrementalFrameDecoder::with_envelope_spec(EnvelopeSpec::PI_RPC);
    let header = b"{\"type\":\"agent_end\",\"messages\":[\"";
    let chunk = vec![b'x'; READ_CHUNK_BYTES];
    let total_chunks = (64 * 1024 * 1024) / READ_CHUNK_BYTES;
    assert!(decoder.push_chunk(header).unwrap().is_none());
    for _ in 0..total_chunks {
        assert!(decoder.push_chunk(&chunk).unwrap().is_none());
        assert!(decoder.capacities().0 <= frame_limit());
        assert!(decoder.capacities().1 <= READ_CHUNK_BYTES);
    }
    assert!(decoder.push_chunk(b"\"]}\nnext\n").unwrap().is_none());
    let env = decoder.take_unadmittable().expect("pi agent_end envelope");
    assert_eq!(env.kind, EnvelopeKind::Notification);
    assert_eq!(
        env.method.map(|m| m.as_str().to_owned()),
        Some("agent_end".to_owned())
    );
    assert_eq!(
        decoder.drain_pending().unwrap().unwrap().as_bytes(),
        b"next"
    );
}

#[test]
fn envelope_scanner_supports_claude_and_pi_dialects_and_dense_inline_scan() {
    let pad = "x".repeat(frame_limit());
    let claude_req = format!(
        "{{\"type\":\"control_request\",\"request_id\":\"req_42\",\"request\":\"{pad}\"}}\n"
    );
    let (_, envs) = decode_all_envelopes(
        EnvelopeSpec::CLAUDE_STREAM_JSON,
        claude_req.as_bytes(),
        READ_CHUNK_BYTES,
    )
    .unwrap();
    assert_eq!(envs[0].kind, EnvelopeKind::Request);
    assert_eq!(
        envs[0].id.as_ref().and_then(EnvelopeId::as_str),
        Some("req_42")
    );
    assert_eq!(
        envs[0].method.map(|m| m.as_str().to_owned()),
        Some("control_request".to_owned())
    );

    let pi_resp = format!("{{\"id\":\"cmd-1\",\"type\":\"response\",\"data\":\"{pad}\"}}\n");
    let (_, envs) =
        decode_all_envelopes(EnvelopeSpec::PI_RPC, pi_resp.as_bytes(), READ_CHUNK_BYTES).unwrap();
    assert_eq!(envs[0].kind, EnvelopeKind::Response);
    assert_eq!(
        envs[0].id.as_ref().and_then(EnvelopeId::as_str),
        Some("cmd-1")
    );

    // Dense <= 1 MiB frame scanned inline via scan_envelope.
    let dense = format!(
        "{{\"id\":12,\"method\":\"session/request_permission\",\"params\":{{\"a\":{}1{}}}}}",
        "[".repeat(40),
        "]".repeat(40)
    );
    let env = scan_envelope(
        dense.as_bytes(),
        EnvelopeSpec::JSON_RPC,
        EnvelopeReason::Dense(crate::transport::StructuralError::Depth),
    );
    assert_eq!(env.kind, EnvelopeKind::Request);
    assert_eq!(env.id, Some(EnvelopeId::Num(12)));
    assert_eq!(
        env.method.map(|m| m.as_str().to_owned()),
        Some("session/request_permission".to_owned())
    );
    assert_eq!(
        env.reason,
        EnvelopeReason::Dense(crate::transport::StructuralError::Depth)
    );
}
