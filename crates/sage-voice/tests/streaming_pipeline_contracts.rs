//! Black-box contract tests for `sage-voice`'s streaming dictation pipeline:
//!
//! Contracts locked in:
//! 1. Word-by-word LocalAgreement stabilization locks agreed prefix words immutably in
//!    `stable_text` while leaving only the newest active tail in `unstable_tail`, never
//!    mutating or duplicating confirmed words on earlier revisions/shifts or `finalize()`.
//! 2. Cold-start `PreLoadBuffer` preserves initial PCM frames while ONNX loads (bounded to 12 s),
//!    generous VAD pre-roll (`>= 400 ms`) preserves leading onset frames, and `StreamResampler`
//!    preserves exact phase continuity across callback boundaries.
//! 3. Natural 400–450 ms mid-sentence pauses do NOT split early in an utterance, ~864 ms silence
//!    commits `Final` cleanly, long speech seals on a brief pause after 8 s (or hard-seals by
//!    10 s) without dropping audio, and `Stop` (`flush()`) flushes trailing speech into `Final`.
//! 4. Perceptual RMS scaling maps typical voice levels (`0.02..=0.10`) into visible waveform
//!    amplitude (`0.35..=0.95`) while silence (`< 0.004`) maps strictly to `0.0`.
//! 5. Capture stream errors: recoverable glitches (WASAPI data-discontinuity `Xrun`, default
//!    device reroute, realtime denial) never end a dictation session, while permission, busy,
//!    and disconnect errors end it with an actionable message.

use std::f32::consts::PI;

use sage_voice::{
    FORCED_SPLIT_SAMPLES, HANGOVER_FRAMES, LocalAgreementStabilizer, MAX_UTTERANCE_SAMPLES,
    MicrophonePermissionStatus, PARTIAL_CADENCE_SAMPLES, PRE_LOAD_MAX_SAMPLES, PRE_ROLL_SAMPLES,
    PreLoadBuffer, SAMPLE_RATE, SegmentAction, SpeechSegmenter, StreamResampler, VAD_FRAME_SAMPLES,
    WorkerEvent, capture_stream_error, scale_rms_to_waveform_level,
};

/// Generates deterministic pitch-modulated harmonic vocal-tract audio that triggers
/// `earshot`'s real neural VAD reliably without any mocks.
fn synth_voiced(duration_ms: usize) -> Vec<f32> {
    let count = (SAMPLE_RATE * duration_ms) / 1000;
    let mut rng: u64 = 0xDEADBEEF;
    let mut phase = 0.0f32;
    (0..count)
        .map(|i| {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((rng >> 48) as i16 as f32 / 32768.0) * 0.03;
            let t = i as f32 / SAMPLE_RATE as f32;
            let f0 = 135.0 + 40.0 * (2.0 * PI * 3.1 * t).sin();
            phase += 2.0 * PI * f0 / SAMPLE_RATE as f32;
            let harmonics: f32 = (1..=6).map(|k| (phase * k as f32).sin() / (k as f32)).sum();
            let envelope = 0.65 + 0.35 * (2.0 * PI * 4.5 * t).sin();
            (noise + harmonics * 0.25 * envelope).clamp(-1.0, 1.0)
        })
        .collect()
}

fn synth_silence(duration_ms: usize) -> Vec<f32> {
    vec![0.0f32; (SAMPLE_RATE * duration_ms) / 1000]
}

#[test]
fn local_agreement_promotes_words_and_keeps_active_tail_bounded() {
    let mut stab = LocalAgreementStabilizer::new();

    let p1 = stab.update("Ship");
    assert_eq!(p1.stable_text, "");
    assert_eq!(p1.unstable_tail, "Ship");

    let p2 = stab.update("Ship this");
    assert_eq!(p2.stable_text, "Ship");
    assert_eq!(p2.unstable_tail, "this");

    let p3 = stab.update("Ship this fix ASAP");
    assert_eq!(p3.stable_text, "Ship this");
    assert_eq!(p3.unstable_tail, "fix ASAP");

    // Trailing punctuation / revision on the active word agrees cleanly on prior words.
    let p4 = stab.update("Ship this fix ASAP, please");
    assert_eq!(p4.stable_text, "Ship this fix ASAP,");
    assert_eq!(p4.unstable_tail, "please");

    // Resetting isolates the next utterance completely.
    stab.reset();
    let next = stab.update("Second sentence");
    assert_eq!(next.stable_text, "");
    assert_eq!(next.unstable_tail, "Second sentence");

    // Backwards-compatible WorkerEvent::Partial deserialization when new fields are absent.
    let legacy_json = r#"{"type":"partial","session_id":"s1","utterance_id":1,"text":"hello"}"#;
    let decoded: WorkerEvent = serde_json::from_str(legacy_json).expect("legacy partial parses");
    assert!(matches!(
        decoded,
        WorkerEvent::Partial {
            text,
            stable_text,
            unstable_tail,
            ..
        } if text == "hello" && stable_text.is_empty() && unstable_tail.is_empty()
    ));
}

#[test]
fn preload_buffer_generous_preroll_and_resampler_continuity_preserve_initial_speech() {
    // 1. PreLoadBuffer preserves FIFO speech captured during cold ONNX load and enforces bound.
    const { assert!(PRE_ROLL_SAMPLES >= (SAMPLE_RATE * 400) / 1000) };
    const { assert!(PRE_LOAD_MAX_SAMPLES == SAMPLE_RATE * 12) };

    let mut preload = PreLoadBuffer::new();
    let leading_silence = synth_silence(500);
    let first_words = synth_voiced(600);
    preload.push_slice(&leading_silence);
    preload.push_slice(&first_words);
    assert_eq!(preload.len(), leading_silence.len() + first_words.len());

    let replayed = preload.drain_all();
    assert!(preload.is_empty());
    assert_eq!(replayed.len(), leading_silence.len() + first_words.len());

    // Replaying buffered audio into real SpeechSegmenter captures speech + >=400ms pre-roll.
    let mut seg = SpeechSegmenter::new();
    let mut actions = seg.push_samples(&replayed);
    if let Some(flushed) = seg.flush() {
        actions.push(flushed);
    }
    let final_audio = actions
        .iter()
        .find_map(|a| match a {
            SegmentAction::Final { audio, .. } => Some(audio),
            _ => None,
        })
        .expect("replayed pre-load speech must produce a Final utterance");
    // Must retain generous pre-roll (~480 ms) plus the voiced body (~600 ms).
    assert!(
        final_audio.len() >= (SAMPLE_RATE * 900) / 1000,
        "expected pre-roll + voiced samples >= 900 ms, got {} samples",
        final_audio.len()
    );

    // Overflow drops oldest samples cleanly while keeping newest samples bounded.
    let mut small = PreLoadBuffer::with_capacity_samples(512);
    let seq: Vec<f32> = (0..700).map(|i| i as f32).collect();
    small.push_slice(&seq);
    assert_eq!(small.len(), 512);
    assert_eq!(small.dropped_oldest(), 188);
    let kept = small.drain_all();
    assert_eq!(kept[0], 188.0);
    assert_eq!(*kept.last().unwrap(), 699.0);

    // 2. Resampler preserves exact phase continuity across 10 ms callback chunks (44.1 -> 16 kHz).
    let total_frames = 4410; // 100 ms at 44.1 kHz
    let stereo: Vec<f32> = (0..total_frames)
        .flat_map(|i| {
            let s = (2.0 * PI * 440.0 * i as f32 / 44_100.0).sin() * 0.4;
            [s, s]
        })
        .collect();
    let mut single_shot = StreamResampler::new(44_100, 2);
    let mut expected = Vec::new();
    single_shot.process_f32(&stereo, &mut expected);

    let mut chunked = StreamResampler::new(44_100, 2);
    let mut actual = Vec::new();
    let mut scratch = Vec::new();
    for chunk in stereo.chunks(441 * 2) {
        chunked.process_f32(chunk, &mut scratch);
        actual.extend_from_slice(&scratch);
    }
    assert_eq!(expected.len(), actual.len());
    let max_diff = expected
        .iter()
        .zip(actual.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_diff < 1e-5,
        "chunked resampling drifted by {max_diff} across callback boundaries"
    );
}

#[test]
fn locked_prefix_is_immutable_across_revisions_shifts_and_finalize() {
    let cases = [
        // (name, seed_partials, revised_partial, expected_stable, expected_tail, final_hyp, expected_final)
        (
            "earlier word revised same length",
            ["we need to ship", "we need to ship this"],
            "we want to ship this fix now",
            "we need to ship this",
            "fix now",
            "we want to ship this fix now.",
            "we need to ship this fix now.",
        ),
        (
            "earlier words contracted (-1 shift)",
            ["I am going home", "I am going home soon"],
            "I'm going home soon today",
            "I am going home soon",
            "today",
            "I'm going home soon today!",
            "I am going home soon today!",
        ),
        (
            "earlier word split (+1 shift)",
            ["cannot ship this", "cannot ship this build"],
            "can not ship this build yet",
            "cannot ship this build",
            "yet",
            "can not ship this build yet.",
            "cannot ship this build yet.",
        ),
        (
            "last locked word revised in place without stealing later repeat",
            ["the fix is done", "the fix is done right"],
            "the fix is down right and done",
            "the fix is done right",
            "and done",
            "the fix is down right and done.",
            "the fix is done right and done.",
        ),
    ];

    for (name, [p1, p2], revised, want_stable, want_tail, final_hyp, want_final) in cases {
        let mut stab = LocalAgreementStabilizer::new();
        let _ = stab.update(p1);
        let seeded = stab.update(p2);
        let locked_prefix = seeded.stable_text.clone();
        assert!(!locked_prefix.is_empty(), "{name}: expected locked prefix");

        let after = stab.update(revised);
        assert!(
            after.stable_text.starts_with(&locked_prefix),
            "{name}: stable_text mutated locked prefix {:?} -> {:?}",
            locked_prefix,
            after.stable_text
        );
        assert_eq!(after.stable_text, want_stable, "{name}: stable_text");
        assert_eq!(after.unstable_tail, want_tail, "{name}: unstable_tail");
        assert_eq!(
            after.full_text,
            format!("{want_stable} {want_tail}"),
            "{name}: full_text must stay monotonic"
        );

        let final_text = stab.finalize(final_hyp);
        assert_eq!(final_text, want_final, "{name}: finalize");

        // Finalize resets state cleanly for the next utterance.
        let fresh = stab.update("Next utterance");
        assert_eq!(fresh.stable_text, "");
        assert_eq!(fresh.unstable_tail, "Next utterance");
    }

    // Transient empty or truncated decode never erases locked words.
    let mut stab = LocalAgreementStabilizer::new();
    let _ = stab.update("Keep locked words");
    let _ = stab.update("Keep locked words safe");
    let empty_partial = stab.update("   ");
    assert_eq!(empty_partial.stable_text, "Keep locked words");
    assert_eq!(empty_partial.full_text, "Keep locked words");
    assert_eq!(stab.finalize(""), "Keep locked words");
}

#[test]
fn mid_sentence_pause_does_not_split_while_long_silence_and_stop_flush_commit_cleanly() {
    const { assert!(PARTIAL_CADENCE_SAMPLES <= (SAMPLE_RATE * 220) / 1000) };
    const {
        assert!(
            HANGOVER_FRAMES * VAD_FRAME_SAMPLES >= (SAMPLE_RATE * 800) / 1000
                && HANGOVER_FRAMES * VAD_FRAME_SAMPLES <= SAMPLE_RATE
        )
    };
    const { assert!(FORCED_SPLIT_SAMPLES == SAMPLE_RATE * 10) };
    const { assert!(MAX_UTTERANCE_SAMPLES == SAMPLE_RATE * 12) };

    let mut seg = SpeechSegmenter::new();

    // Speak first clause (~450 ms) -> emits streaming Partial(s), zero premature Final.
    let part1 = seg.push_samples(&synth_voiced(450));
    assert!(
        part1.iter().any(|a| matches!(
            a,
            SegmentAction::Partial {
                utterance_id: 1,
                ..
            }
        )),
        "fast partial cadence must emit during active speech"
    );
    assert!(
        !part1
            .iter()
            .any(|a| matches!(a, SegmentAction::Final { .. })),
        "active speech must not split prematurely"
    );

    // 450 ms breathing pause mid-sentence must NOT split the utterance.
    let pause = seg.push_samples(&synth_silence(450));
    assert!(
        !pause
            .iter()
            .any(|a| matches!(a, SegmentAction::Final { .. })),
        "450 ms breathing pause must not emit Final"
    );
    assert!(seg.is_speaking());

    // Continue second clause (~400 ms) -> still utterance_id 1.
    let part2 = seg.push_samples(&synth_voiced(400));
    assert!(part2.iter().any(|a| matches!(
        a,
        SegmentAction::Partial {
            utterance_id: 1,
            ..
        }
    )));
    assert!(
        !part2
            .iter()
            .any(|a| matches!(a, SegmentAction::Final { .. }))
    );

    // >950 ms silence commits Final for utterance 1 cleanly.
    let trailing_silence = seg.push_samples(&synth_silence(1050));
    let finals: Vec<_> = trailing_silence
        .iter()
        .filter(|a| {
            matches!(
                a,
                SegmentAction::Final {
                    utterance_id: 1,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(finals.len(), 1, ">950 ms silence must emit one Final");
    assert_eq!(seg.current_utterance_id(), 2);

    // Stop flush during active speech captures trailing words into Final without dropping them.
    let _ = seg.push_samples(&synth_voiced(320));
    let stop_final = seg
        .flush()
        .expect("Stop flush must emit Final for active trailing speech");
    assert!(matches!(
        stop_final,
        SegmentAction::Final {
            utterance_id: 2,
            ref audio
        } if audio.len() >= (SAMPLE_RATE * 300) / 1000
    ));
}

#[test]
fn long_speech_seals_at_brief_pause_after_8s_or_hard_splits_by_10s_without_losing_audio() {
    // 1. Soft clause-break seal: after >= 8 s of speech, a brief ~250 ms dip seals cleanly
    //    well before the 10 s hard split.
    let mut soft = SpeechSegmenter::new();
    let body = soft.push_samples(&synth_voiced(8_200));
    assert!(
        !body
            .iter()
            .any(|a| matches!(a, SegmentAction::Final { .. })),
        "8.2 s of continuous speech should not split before a pause or 10 s cap"
    );
    let dip = soft.push_samples(&synth_silence(280));
    let soft_final = dip
        .iter()
        .find_map(|a| match a {
            SegmentAction::Final {
                utterance_id: 1,
                audio,
            } => Some(audio.len()),
            _ => None,
        })
        .expect("brief dip after 8 s must seal utterance 1 cleanly");
    assert!(
        (SAMPLE_RATE * 8..FORCED_SPLIT_SAMPLES).contains(&soft_final),
        "soft seal audio length {soft_final} should fall between 8 s and 10 s"
    );
    assert_eq!(soft.current_utterance_id(), 2);

    // Resuming speech after soft seal captures audio into utterance 2 without loss.
    let _ = soft.push_samples(&synth_voiced(400));
    let next_final = soft
        .flush()
        .expect("speech after soft seal must flush as utterance 2");
    assert!(matches!(
        next_final,
        SegmentAction::Final {
            utterance_id: 2,
            ref audio
        } if audio.len() >= (SAMPLE_RATE * 350) / 1000
    ));

    // 2. Hard forced split: unbroken 10.6 s monologue seals at 10 s and preserves trailing audio.
    let mut hard = SpeechSegmenter::new();
    let mut actions = hard.push_samples(&synth_voiced(10_600));
    if let Some(tail) = hard.flush() {
        actions.push(tail);
    }
    let finals: Vec<(u64, usize)> = actions
        .iter()
        .filter_map(|a| match a {
            SegmentAction::Final {
                utterance_id,
                audio,
            } => Some((*utterance_id, audio.len())),
            _ => None,
        })
        .collect();
    assert_eq!(
        finals.len(),
        2,
        "10.6 s unbroken speech must hard-split into utterance 1 and trailing utterance 2"
    );
    assert_eq!(finals[0].0, 1);
    assert!(
        (FORCED_SPLIT_SAMPLES..=FORCED_SPLIT_SAMPLES + VAD_FRAME_SAMPLES).contains(&finals[0].1),
        "hard split must seal right at 10 s, got {} samples",
        finals[0].1
    );
    assert_eq!(finals[1].0, 2);
    assert!(
        finals[1].1 >= (SAMPLE_RATE * 400) / 1000,
        "trailing audio after 10 s hard split must not be lost, got {} samples",
        finals[1].1
    );
}

#[test]
fn perceptual_rms_curve_gates_silence_and_fills_visible_waveform_range() {
    for silent in [-0.2, 0.0, 0.001, 0.0039, f32::NAN, f32::NEG_INFINITY] {
        assert_eq!(scale_rms_to_waveform_level(silent), 0.0);
    }

    let voice_levels = [0.02f32, 0.04, 0.06, 0.08, 0.10];
    let mut prev = 0.0f32;
    for rms in voice_levels {
        let amp = scale_rms_to_waveform_level(rms);
        assert!(
            (0.35..=0.95).contains(&amp),
            "voice RMS {rms} mapped to {amp}, expected within 0.35..=0.95"
        );
        assert!(amp > prev, "curve must be strictly monotonic in voice band");
        prev = amp;
    }

    assert!(scale_rms_to_waveform_level(0.15) >= 0.95);
    assert!(scale_rms_to_waveform_level(1.0) <= 1.0);
}

#[test]
fn capture_stream_glitches_keep_session_alive_and_fatal_errors_are_actionable() {
    use cpal::ErrorKind;
    for (kind, needle) in [
        (ErrorKind::Xrun, None),
        (ErrorKind::DeviceChanged, None),
        (ErrorKind::RealtimeDenied, None),
        (
            ErrorKind::PermissionDenied,
            MicrophonePermissionStatus::Denied.actionable_message(),
        ),
        (ErrorKind::DeviceBusy, Some("in use by another app")),
        (
            ErrorKind::DeviceNotAvailable,
            Some("Microphone disconnected"),
        ),
        (
            ErrorKind::BackendError,
            Some("Microphone audio stream failed"),
        ),
    ] {
        let got = capture_stream_error(&cpal::Error::new(kind)).map(|e| e.to_string());
        assert_eq!(got.is_some(), needle.is_some(), "{kind:?}: {got:?}");
        let matches = got
            .as_deref()
            .zip(needle)
            .is_none_or(|(m, n)| m.contains(n));
        assert!(matches, "{kind:?}: {got:?}");
    }
}
