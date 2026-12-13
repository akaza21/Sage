//! Black-box contract tests for `sage-voice`'s streaming dictation pipeline:
//!
//! Contracts locked in:
//! 1. Word-by-word LocalAgreement stabilization promotes agreed prefix words to `stable_text`
//!    while leaving only the newest 1–2 active words in `unstable_tail` (plus serde compatibility).
//! 2. Cold-start `PreLoadBuffer` preserves initial PCM frames while ONNX loads (bounded to 12 s),
//!    generous VAD pre-roll (`>= 400 ms`) preserves leading onset frames, and `StreamResampler`
//!    preserves exact phase continuity across callback boundaries.
//! 3. Natural 450 ms mid-sentence pauses do NOT split the utterance, >1100 ms silence commits
//!    `Final` cleanly, and `Stop` (`flush()`) flushes trailing speech into `Final`.
//! 4. Perceptual RMS scaling maps typical voice levels (`0.02..=0.10`) into visible waveform
//!    amplitude (`0.35..=0.95`) while silence (`< 0.004`) maps strictly to `0.0`.

use std::f32::consts::PI;

use sage_voice::{
    HANGOVER_FRAMES, LocalAgreementStabilizer, PARTIAL_CADENCE_SAMPLES, PRE_LOAD_MAX_SAMPLES,
    PRE_ROLL_SAMPLES, PreLoadBuffer, SAMPLE_RATE, SegmentAction, SpeechSegmenter, StreamResampler,
    VAD_FRAME_SAMPLES, WorkerEvent, scale_rms_to_waveform_level,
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
fn mid_sentence_pause_does_not_split_while_long_silence_and_stop_flush_commit_cleanly() {
    const { assert!(PARTIAL_CADENCE_SAMPLES <= (SAMPLE_RATE * 220) / 1000) };
    const { assert!(HANGOVER_FRAMES * VAD_FRAME_SAMPLES >= SAMPLE_RATE) };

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

    // >1150 ms silence commits Final for utterance 1 cleanly.
    let trailing_silence = seg.push_samples(&synth_silence(1300));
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
    assert_eq!(finals.len(), 1, ">1100 ms silence must emit one Final");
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
