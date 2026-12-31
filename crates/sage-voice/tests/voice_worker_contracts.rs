use std::f32::consts::PI;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use cpal::ErrorKind;
use sage_test_support::temp_dir::TestTempDir;
use sage_voice::{
    CaptureFeed, SoundSource, VOICE_WORKER_ARG, VoiceError, VoiceTranscriber, WorkerCommand,
    WorkerEvent, read_frame, run_stdio_worker_with_harness_if_requested, write_frame,
};

fn synth_voiced_frame(phase: &mut f32, idx: &mut u64) -> [f32; 480] {
    let mut out = [0.0f32; 480];
    for sample in &mut out {
        let t = *idx as f32 / 48_000.0;
        let f0 = 140.0 + 35.0 * (2.0 * PI * 3.0 * t).sin();
        *phase += 2.0 * PI * f0 / 48_000.0;
        let harmonics: f32 = (1..=5).map(|k| (*phase * k as f32).sin() / k as f32).sum();
        *sample = (harmonics * 0.3).clamp(-1.0, 1.0);
        *idx = idx.wrapping_add(1);
    }
    out
}

fn glitching_tone(_: Option<&str>, feed: CaptureFeed) -> Result<SoundSource, VoiceError> {
    let (mut on_samples, mut on_error) = feed.callbacks(48_000, 1);
    let (open, closed): (Sender<()>, _) = channel();
    std::thread::spawn(move || {
        let (mut phase, mut idx) = (0.0f32, 0u64);
        while closed.recv_timeout(Duration::from_millis(10)) == Err(RecvTimeoutError::Timeout) {
            let frame = synth_voiced_frame(&mut phase, &mut idx);
            on_samples(&frame);
            on_error(cpal::Error::new(ErrorKind::Xrun));
        }
    });
    Ok(Box::new(open))
}

struct RecordingTranscriber {
    model_id: String,
    log_path: PathBuf,
}

impl VoiceTranscriber for RecordingTranscriber {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn transcribe(&mut self, samples: &[f32]) -> Result<String, VoiceError> {
        Ok(format!("{} samples={}", self.model_id, samples.len()))
    }
}

impl Drop for RecordingTranscriber {
    fn drop(&mut self) {
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
            .and_then(|mut f| writeln!(f, "drop:{}", self.model_id));
    }
}

fn test_model_loader(
    model_id: &str,
    model_dir: &Path,
    _ort_lib_path: &Path,
) -> Result<Box<dyn VoiceTranscriber>, VoiceError> {
    if model_id == "fail-once" {
        return Err(VoiceError::UnknownModel(model_id.to_owned()));
    }
    let log_path = model_dir.join("lifecycle.log");
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .and_then(|mut f| writeln!(f, "load:{model_id}"));
    Ok(Box::new(RecordingTranscriber {
        model_id: model_id.to_owned(),
        log_path,
    }))
}

fn send(stdin: &mut impl Write, command: WorkerCommand) {
    write_frame(stdin, &command).expect("send to the worker");
}

fn wait_event(stdout: &mut impl Read, mut pred: impl FnMut(&WorkerEvent) -> bool) -> WorkerEvent {
    loop {
        let event = read_frame::<WorkerEvent>(stdout)
            .expect("read from worker")
            .expect("unexpected worker EOF");
        if pred(&event) {
            return event;
        }
    }
}

fn wait_log_contains(log_path: &Path, expected_count: usize, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let text = fs::read_to_string(log_path).unwrap_or_default();
        let count = text.lines().filter(|l| *l == needle).count();
        if count >= expected_count {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "expected {expected_count} occurrences of {needle:?}, got {count} in:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn main() {
    run_stdio_worker_with_harness_if_requested(glitching_tone, test_model_loader);

    let temp = TestTempDir::new("sage-voice-worker");
    let log_path = temp.path().join("lifecycle.log");

    let mut worker = Command::new(std::env::current_exe().expect("own path"))
        .arg(VOICE_WORKER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the worker");
    let mut stdin = worker.stdin.take().expect("stdin");
    let mut stdout = worker.stdout.take().expect("stdout");

    // 1. Failed load transitions cleanly back to Idle so a subsequent valid load succeeds.
    send(
        &mut stdin,
        WorkerCommand::Load {
            model_id: "fail-once".into(),
            model_dir: temp.path().to_path_buf(),
            ort_lib_path: temp.path().join("ort"),
        },
    );
    let err = wait_event(&mut stdout, |e| matches!(e, WorkerEvent::Error { .. }));
    assert!(matches!(
        err,
        WorkerEvent::Error {
            session_id: None,
            ..
        }
    ));

    // 2. Load model-a, configure short idle timeout, run turn 1, verify idle drop + cold wake on turn 2.
    send(
        &mut stdin,
        WorkerCommand::SetIdleTimeout {
            timeout_ms: Some(120),
        },
    );
    send(
        &mut stdin,
        WorkerCommand::Load {
            model_id: "model-a".into(),
            model_dir: temp.path().to_path_buf(),
            ort_lib_path: temp.path().join("ort"),
        },
    );
    let loaded = wait_event(&mut stdout, |e| matches!(e, WorkerEvent::Loaded { .. }));
    assert!(matches!(loaded, WorkerEvent::Loaded { model_id } if model_id == "model-a"));

    send(
        &mut stdin,
        WorkerCommand::StartSession {
            session_id: "turn-1".into(),
            device_id: None,
        },
    );
    let mut levels = 0;
    wait_event(&mut stdout, |e| {
        if matches!(e, WorkerEvent::AudioLevel { .. }) {
            levels += 1;
        }
        levels >= 12
    });
    send(
        &mut stdin,
        WorkerCommand::StopSession {
            session_id: "turn-1".into(),
            flush: true,
        },
    );
    let mut saw_final_1 = false;
    let end1 = wait_event(&mut stdout, |e| {
        if let WorkerEvent::Final { text, .. } = e {
            assert!(text.starts_with("model-a"));
            saw_final_1 = true;
        }
        matches!(e, WorkerEvent::SessionEnded { .. })
    });
    assert!(matches!(end1, WorkerEvent::SessionEnded { reason, .. } if reason == "stopped"));
    assert!(saw_final_1, "turn-1 flush must emit Final");

    // Idle timeout releases model-a without exiting the worker.
    wait_log_contains(&log_path, 1, "drop:model-a");

    // Turn 2 cold-wakes model-a automatically without requiring a fresh Load command.
    send(
        &mut stdin,
        WorkerCommand::StartSession {
            session_id: "turn-2".into(),
            device_id: None,
        },
    );
    let woke = wait_event(&mut stdout, |e| matches!(e, WorkerEvent::Loaded { .. }));
    assert!(matches!(woke, WorkerEvent::Loaded { model_id } if model_id == "model-a"));
    // Unload requested mid-session must NOT discard the active transcription.
    send(&mut stdin, WorkerCommand::Unload);
    let mut levels2 = 0;
    wait_event(&mut stdout, |e| {
        if matches!(e, WorkerEvent::AudioLevel { .. }) {
            levels2 += 1;
        }
        levels2 >= 12
    });
    send(
        &mut stdin,
        WorkerCommand::StopSession {
            session_id: "turn-2".into(),
            flush: true,
        },
    );
    let mut saw_final_2 = false;
    let end2 = wait_event(&mut stdout, |e| {
        if let WorkerEvent::Final { text, .. } = e {
            assert!(text.starts_with("model-a"));
            saw_final_2 = true;
        }
        matches!(e, WorkerEvent::SessionEnded { .. })
    });
    assert!(matches!(end2, WorkerEvent::SessionEnded { reason, .. } if reason == "stopped"));
    assert!(
        saw_final_2,
        "deferred Unload must not drop active turn-2 Final"
    );
    wait_log_contains(&log_path, 2, "drop:model-a");

    // 3. Model switch drops model-a immediately and loads model-b, then cancel-stop & Shutdown exit cleanly.
    send(
        &mut stdin,
        WorkerCommand::SetIdleTimeout { timeout_ms: None },
    );
    send(
        &mut stdin,
        WorkerCommand::Load {
            model_id: "model-a".into(),
            model_dir: temp.path().to_path_buf(),
            ort_lib_path: temp.path().join("ort"),
        },
    );
    let _ = wait_event(&mut stdout, |e| matches!(e, WorkerEvent::Loaded { .. }));
    send(
        &mut stdin,
        WorkerCommand::Load {
            model_id: "model-b".into(),
            model_dir: temp.path().to_path_buf(),
            ort_lib_path: temp.path().join("ort"),
        },
    );
    let switched = wait_event(&mut stdout, |e| matches!(e, WorkerEvent::Loaded { .. }));
    assert!(matches!(switched, WorkerEvent::Loaded { model_id } if model_id == "model-b"));
    wait_log_contains(&log_path, 3, "drop:model-a");

    send(
        &mut stdin,
        WorkerCommand::StartSession {
            session_id: "turn-3".into(),
            device_id: None,
        },
    );
    send(
        &mut stdin,
        WorkerCommand::StopSession {
            session_id: "turn-3".into(),
            flush: false,
        },
    );
    let end3 = wait_event(&mut stdout, |e| {
        matches!(e, WorkerEvent::SessionEnded { .. })
    });
    assert!(matches!(end3, WorkerEvent::SessionEnded { reason, .. } if reason == "cancelled"));

    send(&mut stdin, WorkerCommand::Shutdown);
    assert!(worker.wait().expect("worker ends").success());
    wait_log_contains(&log_path, 1, "drop:model-b");
}
