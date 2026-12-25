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
fn envelope_scanner_reads_every_harness_dialect_and_never_takes_a_request_for_a_response() {
    let rpc = EnvelopeSpec::JSON_RPC;
    let claude = EnvelopeSpec::CLAUDE_STREAM_JSON;
    let pi = EnvelopeSpec::PI_RPC;
    let (request, response) = (EnvelopeKind::Request, EnvelopeKind::Response);
    for (spec, raw, kind, id) in [
        (rpc, r#"{"id":7,"params":"","method":"x"}"#, request, "7"),
        (rpc, r#"{"id":7,"result":{"method":"x"}}"#, response, "7"),
        (rpc, r#"{"id":7,"methods":"x","result":""}"#, response, "7"),
        (rpc, r#"{"result":true,"\u0069d":99}"#, response, "99"),
        (rpc, r#"{"id":7,"result":"\uD83D\uDE00"}"#, response, "7"),
        (
            claude,
            r#"{"type":"control_request","request_id":"req_42"}"#,
            request,
            "req_42",
        ),
        (pi, r#"{"id":"cmd-1","type":"response"}"#, response, "cmd-1"),
    ] {
        let envelope = scan_envelope(raw.as_bytes(), spec, EnvelopeReason::Oversize);
        assert_eq!(envelope.kind, kind, "{raw}");
        let found = envelope.id.unwrap();
        let number = found.as_u64().map(|number| number.to_string());
        assert_eq!(found.as_str().or(number.as_deref()), Some(id), "{raw}");
    }
    for malformed in [
        r#"{"result":""}"#,
        r#"{"id":7,"id":8,"result":""}"#,
        r#"{"id":null,"result":""}"#,
        r#"{"id":7,"result":"ok","error":""}"#,
        r#"{"method":"a","method":"b","params":""}"#,
        r#"{"id":7,"result":"\uD83D"}"#,
        r#"{"id":7,"result":"\uDE00"}"#,
        r#"{"id":7,"result":"\uD83D\u0041"}"#,
        r#"{"id":7,"result":"\uD83D\n"}"#,
    ] {
        let envelope = scan_envelope(malformed.as_bytes(), rpc, EnvelopeReason::Oversize);
        assert_eq!(envelope.kind, EnvelopeKind::Malformed, "{malformed}");
    }
}

#[test]
fn envelope_scanner_validates_split_utf8_across_every_chunk_offset() {
    let prefix = "{\"id\":5,\"result\":\"é中😀";
    let pad = "a".repeat(frame_limit());
    let raw = format!("{prefix}{pad}é中😀\"}}\n");
    for chunk_size in [1, 2, 3] {
        let (_, envelopes) =
            decode_all_envelopes(EnvelopeSpec::JSON_RPC, raw.as_bytes(), chunk_size).unwrap();
        assert_eq!(envelopes.len(), 1);
        assert_eq!(envelopes[0].kind, EnvelopeKind::Response);
        assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(5)));
    }
}

#[test]
fn an_oversized_line_is_skipped_in_constant_memory_and_keeps_its_id_and_method() {
    let deep = format!(
        "{{\"params\":{}\"{}\"{},\"id\":11,\"method\":\"deep/req\"}}\n",
        "[".repeat(200),
        "x".repeat(8 * frame_limit()),
        "]".repeat(200)
    );
    let (frames, envelopes) = decode_all_envelopes(
        EnvelopeSpec::JSON_RPC,
        format!("{deep}next\n").as_bytes(),
        READ_CHUNK_BYTES,
    )
    .unwrap();
    assert_eq!(frames, [b"next"]);
    assert_eq!(envelopes.len(), 1);
    assert_eq!(envelopes[0].kind, EnvelopeKind::Request);
    assert_eq!(envelopes[0].id, Some(EnvelopeId::Num(11)));
    assert_eq!(envelopes[0].method.unwrap().as_str(), "deep/req");
    assert!(envelopes[0].dense_depth_exceeded);
}
