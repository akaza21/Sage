//! Out-of-process `sage-voice` model downloader and `--voice-worker` dictation controller.
//!
//! Zero RAM / zero child processes at startup; spawns `--voice-worker` only while dictating.
//! Opens microphone capture at 0 ms before ONNX load finishes, streams 30 Hz perceptual waveform
//! telemetry, and gives `Stop` (`flush = true`) a bounded window to drain and decode trailing speech.

#[path = "voice_telemetry.rs"]
mod telemetry;
#[path = "voice_worker_events.rs"]
mod worker_events;

use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sage_voice::{
    MicrophonePermissionStatus, OrtRuntimeSpec, VOICE_WORKER_ARG, VoiceDownloadProgress,
    VoiceInputDevice, VoicePaths, WorkerCommand, current_ort_runtime_spec, delete_all_artifacts,
    download_all_artifacts, list_input_devices, preflight_microphone_permission,
    query_microphone_permission, request_microphone_permission, write_frame,
};
use tokio::sync::broadcast;

use self::telemetry::LiveVoiceTelemetry;
pub(crate) use self::telemetry::VoiceLiveSnapshot;
use super::BackendEvent;

const ANNOTATION_VOICE_WIRE_PREFIX: &str = "\x1fannotation:";
const DATABASE_CLOSE_LIMIT: Duration = Duration::from_secs(1);

#[cfg(windows)]
pub(crate) fn shutdown_limit() -> Duration {
    sage_acp_core::close_budget() * 2 + DATABASE_CLOSE_LIMIT
}
const REAP_POLL_INTERVAL: Duration = Duration::from_millis(25);
const REAP_POLLS_FLUSH: usize = 72; // 1.8 s budget for lossless Stop final decode
const REAP_POLLS_CANCEL: usize = 12; // 300 ms fast exit on Cancel

pub(super) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RuntimeVoiceTarget {
    Composer(String),
    Annotation(String),
}

impl RuntimeVoiceTarget {
    fn wire_key(&self) -> String {
        match self {
            Self::Composer(chat_key) => chat_key.clone(),
            Self::Annotation(target_id) => format!("{ANNOTATION_VOICE_WIRE_PREFIX}{target_id}"),
        }
    }
}

struct ActiveDictation {
    session_id: String,
    worker: Option<Worker>,
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
}

impl Worker {
    fn launch(
        paths: &VoicePaths,
        ort: OrtRuntimeSpec,
        session_id: &str,
        device_id: Option<String>,
    ) -> Result<(Self, ChildStdout), String> {
        let exe = std::env::current_exe()
            .map_err(|err| format!("Failed to resolve Sage executable: {err}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg(VOICE_WORKER_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = sage_process::spawn::spawn_std(&mut cmd)
            .map_err(|err| format!("Failed to launch sage-voice worker: {err}"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "sage-voice worker stdin unavailable.".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "sage-voice worker stdout unavailable.".to_owned())?;

        // Send StartSession FIRST so the worker opens cpal capture at 0 ms while Load runs
        // asynchronously on a background thread and replays buffered audio once ready.
        write_frame(
            &mut stdin,
            &WorkerCommand::StartSession {
                session_id: session_id.to_owned(),
                device_id,
            },
        )
        .map_err(|err| format!("Failed to start voice capture: {err}"))?;
        write_frame(
            &mut stdin,
            &WorkerCommand::Load {
                model_dir: paths.model_dir(),
                ort_lib_path: paths.ort_library_path(ort),
            },
        )
        .map_err(|err| format!("Failed to load voice model: {err}"))?;
        Ok((Self { child, stdin }, stdout))
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) struct VoiceManager {
    voice_root: PathBuf,
    events: broadcast::Sender<BackendEvent>,
    download_cancel: Mutex<Option<Arc<AtomicBool>>>,
    dictation: Mutex<Option<ActiveDictation>>,
    telemetry: Mutex<LiveVoiceTelemetry>,
    pre_dictation_draft: Mutex<Option<(String, String)>>,
}

impl VoiceManager {
    pub(super) fn new(
        profile_dir: &std::path::Path,
        events: broadcast::Sender<BackendEvent>,
    ) -> Self {
        Self {
            voice_root: profile_dir.join("voice"),
            events,
            download_cancel: Mutex::new(None),
            dictation: Mutex::new(None),
            telemetry: Mutex::new(LiveVoiceTelemetry::default()),
            pre_dictation_draft: Mutex::new(None),
        }
    }

    pub(super) fn live_snapshot(&self) -> VoiceLiveSnapshot {
        lock_or_recover(&self.telemetry).snapshot()
    }

    pub(super) fn has_active_worker(&self) -> bool {
        lock_or_recover(&self.dictation).is_some()
    }

    pub(super) fn paths(&self) -> VoicePaths {
        VoicePaths::new(self.voice_root.clone())
    }

    pub(super) fn start_download(self: &Arc<Self>) -> Result<(), String> {
        let ort = current_ort_runtime_spec()
            .ok_or_else(|| "Voice dictation is not supported on this platform.".to_owned())?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut slot = lock_or_recover(&self.download_cancel);
            if slot.is_some() {
                return Err("Voice model download is already in progress.".into());
            }
            *slot = Some(Arc::clone(&cancel));
        }

        let mgr = Arc::clone(self);
        std::thread::Builder::new()
            .name("sage-voice-download".into())
            .spawn(move || {
                let paths = mgr.paths();
                let ev = mgr.events.clone();
                let res = download_all_artifacts(&paths, ort, &cancel, |progress| {
                    let _ = ev.send(BackendEvent::VoiceProgress(progress));
                })
                .map_err(|err| err.to_string());
                *lock_or_recover(&mgr.download_cancel) = None;
                let _ = mgr.events.send(BackendEvent::VoiceDownloadFinished(res));
            })
            .map_err(|err| format!("Failed to start download thread: {err}"))?;
        Ok(())
    }

    pub(super) fn start_dictation(
        self: &Arc<Self>,
        target: RuntimeVoiceTarget,
        device_id: Option<String>,
    ) -> Result<String, String> {
        let ort = current_ort_runtime_spec()
            .ok_or_else(|| "Voice dictation is not supported on this platform.".to_owned())?;
        let paths = self.paths();
        if !paths.is_ready_fast(ort) {
            return Err("Download offline voice models in Settings -> Voice first.".into());
        }
        preflight_microphone_permission(query_microphone_permission(), || {
            request_microphone_permission(None)
        })
        .map_err(|err| err.to_string())?;
        self.stop_dictation(false);

        let session_id = uuid::Uuid::new_v4().to_string();
        let wire_key = target.wire_key();
        *lock_or_recover(&self.dictation) = Some(ActiveDictation {
            session_id: session_id.clone(),
            worker: None,
        });
        *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry {
            session_id: Some(session_id.clone()),
            started_at: Some(Instant::now()),
            ..LiveVoiceTelemetry::default()
        };

        let mgr = Arc::clone(self);
        let started = session_id.clone();
        std::thread::Builder::new()
            .name("sage-voice-reader".into())
            .spawn(move || {
                let launched = Worker::launch(&paths, ort, &session_id, device_id);
                let mut stdout = match mgr.admit_worker(&session_id, launched) {
                    Ok(Some(stdout)) => stdout,
                    Ok(None) => return,
                    Err(error) => {
                        mgr.send_ended(session_id, Some(error));
                        return;
                    }
                };
                let error = mgr.forward_worker_events(&mut stdout, &session_id, &wire_key);
                let mut slot = lock_or_recover(&mgr.dictation);
                if slot.as_ref().is_some_and(|d| d.session_id == session_id)
                    && let Some(mut worker) = slot.take().and_then(|active| active.worker)
                {
                    let _ = write_frame(&mut worker.stdin, &WorkerCommand::Shutdown);
                    worker.kill();
                }
                drop(slot);
                mgr.send_ended(session_id, error);
            })
            .map_err(|err| {
                self.stop_dictation(false);
                format!("Failed to start voice dictation: {err}")
            })?;
        Ok(started)
    }

    fn send_ended(&self, session_id: String, error: Option<String>) {
        let _ = self
            .events
            .send(BackendEvent::VoiceDictationEnded { session_id, error });
    }

    fn admit_worker(
        &self,
        session_id: &str,
        launched: Result<(Worker, ChildStdout), String>,
    ) -> Result<Option<ChildStdout>, String> {
        let mut slot = lock_or_recover(&self.dictation);
        let Some(active) = slot.as_mut().filter(|d| d.session_id == session_id) else {
            drop(slot);
            if let Ok((mut worker, _)) = launched {
                worker.kill();
            }
            return Ok(None);
        };
        match launched {
            Ok((worker, stdout)) => {
                active.worker = Some(worker);
                Ok(Some(stdout))
            }
            Err(error) => {
                *slot = None;
                *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
                Err(error)
            }
        }
    }

    pub(super) fn stop_dictation(&self, flush: bool) {
        if !flush {
            *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
        }
        let Some(active) = lock_or_recover(&self.dictation).take() else {
            return;
        };
        if let Some(Worker {
            mut child,
            mut stdin,
        }) = active.worker
        {
            let _ = write_frame(
                &mut stdin,
                &WorkerCommand::StopSession {
                    session_id: active.session_id,
                    flush,
                },
            );
            let _ = write_frame(&mut stdin, &WorkerCommand::Shutdown);
            drop(stdin);
            let polls = if flush {
                REAP_POLLS_FLUSH
            } else {
                REAP_POLLS_CANCEL
            };
            let _ = std::thread::Builder::new()
                .name("sage-voice-reap".into())
                .spawn(move || {
                    for _ in 0..polls {
                        if child.try_wait().ok().flatten().is_some() {
                            return;
                        }
                        std::thread::sleep(REAP_POLL_INTERVAL);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                });
        } else {
            *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
            self.send_ended(active.session_id, None);
        }
    }
}

impl super::BackendRuntime {
    pub fn voice_is_ready(&self) -> bool {
        current_ort_runtime_spec().is_some_and(|ort| self.inner.voice.paths().is_ready_fast(ort))
    }

    pub fn has_active_voice_worker(&self) -> bool {
        self.inner.voice.has_active_worker()
    }

    /// Canonical wire key encoding for `VoiceTarget::Annotation`.
    pub fn encode_annotation_voice_wire_key(target_id: &str) -> String {
        format!("{ANNOTATION_VOICE_WIRE_PREFIX}{target_id}")
    }

    /// Decodes a wire key back into an annotation target ID if prefixed as annotation voice.
    pub fn decode_annotation_voice_wire_key(raw: &str) -> Option<&str> {
        raw.strip_prefix(ANNOTATION_VOICE_WIRE_PREFIX)
    }

    /// Returns live capture telemetry including rolling 96-sample waveform history.
    pub(crate) fn voice_live_snapshot(&self) -> VoiceLiveSnapshot {
        self.inner.voice.live_snapshot()
    }

    /// Pushes an audio RMS sample into the rolling 96-sample live waveform history.
    pub fn record_voice_audio_level(&self, rms: f32) {
        lock_or_recover(&self.inner.voice.telemetry).push_audio_level(rms);
    }

    pub(crate) fn set_voice_pre_dictation_draft(&self, draft: Option<(String, String)>) {
        *lock_or_recover(&self.inner.voice.pre_dictation_draft) = draft;
    }

    pub(crate) fn has_voice_pre_dictation_draft(&self, chat_key: &str) -> bool {
        lock_or_recover(&self.inner.voice.pre_dictation_draft)
            .as_ref()
            .is_some_and(|(k, _)| k == chat_key)
    }

    pub(crate) fn take_voice_pre_dictation_draft(&self) -> Option<(String, String)> {
        lock_or_recover(&self.inner.voice.pre_dictation_draft).take()
    }

    pub fn voice_input_devices(&self) -> Vec<VoiceInputDevice> {
        list_input_devices().unwrap_or_default()
    }

    pub fn microphone_permission_status(&self) -> MicrophonePermissionStatus {
        query_microphone_permission()
    }

    pub fn start_voice_download(&self) -> Result<(), String> {
        self.inner.voice.start_download()
    }

    pub fn cancel_voice_download(&self) {
        if let Some(flag) = lock_or_recover(&self.inner.voice.download_cancel).as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn delete_voice_models(&self) -> Result<(), String> {
        self.cancel_voice_download();
        self.inner.voice.stop_dictation(false);
        delete_all_artifacts(&self.inner.voice.paths())
            .map_err(|err| format!("Failed to remove voice models: {err}"))
    }

    fn start_dictation_target(&self, target: RuntimeVoiceTarget) -> Result<String, String> {
        let device_id = self
            .inner
            .settings
            .voice_preferences()
            .ok()
            .and_then(|p| p.input_device_id);
        self.inner.voice.start_dictation(target, device_id)
    }

    pub fn start_voice_dictation(&self, target_chat_id: String) -> Result<String, String> {
        self.start_dictation_target(RuntimeVoiceTarget::Composer(target_chat_id))
    }

    pub fn start_annotation_voice_dictation(&self, target_id: String) -> Result<String, String> {
        self.start_dictation_target(RuntimeVoiceTarget::Annotation(target_id))
    }

    pub fn stop_voice_dictation(&self, flush: bool) {
        self.inner.voice.stop_dictation(flush);
    }

    pub fn shutdown_background_workers(&self) {
        self.cancel_clones();
        self.cancel_voice_download();
        self.inner.voice.stop_dictation(false);
        let _ = self.inner.acp.shutdown_blocking();
        let database = self.inner.database.clone();
        let closing = self
            .inner
            .tokio
            .spawn_blocking(move || database.checkpoint_and_close());
        let closed = self
            .inner
            .tokio
            .block_on(async { tokio::time::timeout(DATABASE_CLOSE_LIMIT, closing).await });
        match closed {
            Ok(Ok(Err(error))) => tracing::warn!(%error, "could not close the database cleanly"),
            Err(_) => tracing::warn!("the database was still busy, the next start cleans it up"),
            _ => {}
        }
    }
}

pub type VoiceProgressDto = VoiceDownloadProgress;
