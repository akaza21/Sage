//! Out-of-process `sage-voice` model downloader and `--voice-worker` dictation controller.
//!
//! Zero RAM / zero child processes at startup; spawns `--voice-worker` only while dictating.
//! Opens microphone capture at 0 ms before ONNX load finishes, streams 30 Hz perceptual waveform
//! telemetry, and gives `Stop` (`flush = true`) a bounded window to drain and decode trailing speech.

#[path = "voice_telemetry.rs"]
mod telemetry;

use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sage_voice::{
    MicrophonePermissionMachine, MicrophonePermissionStatus, VOICE_WORKER_ARG,
    VoiceDownloadProgress, VoiceInputDevice, VoicePaths, WorkerCommand, WorkerEvent,
    current_ort_runtime_spec, delete_all_artifacts, download_all_artifacts, list_input_devices,
    query_microphone_permission, read_frame, request_microphone_permission, write_frame,
};
use tokio::sync::broadcast;

use self::telemetry::LiveVoiceTelemetry;
pub(crate) use self::telemetry::VoiceLiveSnapshot;
use super::BackendEvent;

const ANNOTATION_VOICE_WIRE_PREFIX: &str = "\x1fannotation:";
const REAP_POLL_INTERVAL: Duration = Duration::from_millis(25);
const REAP_POLLS_FLUSH: usize = 72; // 1.8 s budget for lossless Stop final decode
const REAP_POLLS_CANCEL: usize = 12; // 300 ms fast exit on Cancel

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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
    child: Child,
    stdin: ChildStdin,
}

pub(super) struct VoiceManager {
    voice_root: PathBuf,
    events: broadcast::Sender<BackendEvent>,
    download_cancel: Mutex<Option<Arc<AtomicBool>>>,
    dictation: Mutex<Option<ActiveDictation>>,
    telemetry: Mutex<LiveVoiceTelemetry>,
    pre_dictation_draft: Mutex<Option<(String, String)>>,
    mic_permission: Mutex<MicrophonePermissionMachine>,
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
            mic_permission: Mutex::new(MicrophonePermissionMachine::default()),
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
    ) -> Result<(), String> {
        let ort = current_ort_runtime_spec()
            .ok_or_else(|| "Voice dictation is not supported on this platform.".to_owned())?;
        let paths = self.paths();
        if !paths.is_ready_fast(ort) {
            return Err("Download offline voice models in Settings -> Voice first.".into());
        }
        let os_perm = query_microphone_permission();
        lock_or_recover(&self.mic_permission)
            .preflight_capture(os_perm, request_microphone_permission)
            .map_err(|err| err.to_string())?;
        self.stop_dictation(false);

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
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "sage-voice worker stdout unavailable.".to_owned())?;

        let session_id = uuid::Uuid::new_v4().to_string();
        // Send StartSession FIRST so the worker opens cpal capture at 0 ms while Load runs
        // asynchronously on a background thread and replays buffered audio once ready.
        write_frame(
            &mut stdin,
            &WorkerCommand::StartSession {
                session_id: session_id.clone(),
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

        let wire_key = target.wire_key();
        *lock_or_recover(&self.dictation) = Some(ActiveDictation {
            session_id: session_id.clone(),
            child,
            stdin,
        });
        *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry {
            session_id: Some(session_id.clone()),
            started_at: Some(Instant::now()),
            ..LiveVoiceTelemetry::default()
        };

        let mgr = Arc::clone(self);
        std::thread::Builder::new()
            .name("sage-voice-reader".into())
            .spawn(move || {
                let mut last_error: Option<String> = None;
                while let Ok(Some(event)) = read_frame::<WorkerEvent>(&mut stdout) {
                    match event {
                        WorkerEvent::Loaded { .. } => {
                            let mut t = lock_or_recover(&mgr.telemetry);
                            if t.session_id.as_deref() == Some(session_id.as_str()) {
                                t.model_loaded = true;
                            }
                        }
                        WorkerEvent::AudioLevel { rms } => {
                            let mut t = lock_or_recover(&mgr.telemetry);
                            if t.session_id.as_deref() == Some(session_id.as_str()) {
                                t.push_audio_level(rms);
                            }
                        }
                        WorkerEvent::Partial {
                            text,
                            stable_text,
                            unstable_tail,
                            ..
                        } => {
                            let mut t = lock_or_recover(&mgr.telemetry);
                            if t.session_id.as_deref() == Some(session_id.as_str()) {
                                t.model_loaded = true;
                            }
                            drop(t);
                            let _ = mgr.events.send(BackendEvent::VoiceDictationEvent {
                                target_chat_id: wire_key.clone(),
                                text,
                                stable_text,
                                unstable_tail,
                                is_final: false,
                            });
                        }
                        WorkerEvent::Final { text, .. } => {
                            let mut t = lock_or_recover(&mgr.telemetry);
                            if t.session_id.as_deref() == Some(session_id.as_str()) {
                                t.model_loaded = true;
                            }
                            drop(t);
                            let _ = mgr.events.send(BackendEvent::VoiceDictationEvent {
                                target_chat_id: wire_key.clone(),
                                text,
                                stable_text: String::new(),
                                unstable_tail: String::new(),
                                is_final: true,
                            });
                        }
                        WorkerEvent::Error { message, .. } => {
                            last_error = Some(message);
                        }
                        WorkerEvent::SessionEnded { .. } => break,
                    }
                }
                {
                    let mut t = lock_or_recover(&mgr.telemetry);
                    if t.session_id.as_deref() == Some(session_id.as_str()) {
                        *t = LiveVoiceTelemetry::default();
                    }
                }
                let mut slot = lock_or_recover(&mgr.dictation);
                if slot.as_ref().is_some_and(|d| d.session_id == session_id)
                    && let Some(mut active) = slot.take()
                {
                    let _ = write_frame(&mut active.stdin, &WorkerCommand::Shutdown);
                    let _ = active.child.kill();
                    let _ = active.child.wait();
                }
                let _ = mgr
                    .events
                    .send(BackendEvent::VoiceDictationEnded { error: last_error });
            })
            .ok();
        Ok(())
    }

    pub(super) fn stop_dictation(&self, flush: bool) {
        if !flush {
            *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
        }
        let active = lock_or_recover(&self.dictation).take();
        if let Some(mut active) = active {
            let _ = write_frame(
                &mut active.stdin,
                &WorkerCommand::StopSession {
                    session_id: active.session_id,
                    flush,
                },
            );
            let _ = write_frame(&mut active.stdin, &WorkerCommand::Shutdown);
            drop(active.stdin);
            let polls = if flush {
                REAP_POLLS_FLUSH
            } else {
                REAP_POLLS_CANCEL
            };
            let _ = std::thread::Builder::new()
                .name("sage-voice-reap".into())
                .spawn(move || {
                    for _ in 0..polls {
                        if active.child.try_wait().ok().flatten().is_some() {
                            return;
                        }
                        std::thread::sleep(REAP_POLL_INTERVAL);
                    }
                    let _ = active.child.kill();
                    let _ = active.child.wait();
                });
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
        let os = query_microphone_permission();
        lock_or_recover(&self.inner.voice.mic_permission).sync_os_status(os)
    }

    pub fn request_microphone_permission(&self) -> Result<MicrophonePermissionStatus, String> {
        let os = query_microphone_permission();
        match lock_or_recover(&self.inner.voice.mic_permission)
            .preflight_capture(os, request_microphone_permission)
        {
            Ok(()) => Ok(MicrophonePermissionStatus::Granted),
            Err(sage_voice::VoiceError::MicrophonePermissionPrompting) => {
                Ok(MicrophonePermissionStatus::Prompting)
            }
            Err(err) => Err(err.to_string()),
        }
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

    fn start_dictation_target(&self, target: RuntimeVoiceTarget) -> Result<(), String> {
        let device_id = self
            .inner
            .settings
            .voice_preferences()
            .ok()
            .and_then(|p| p.input_device_id);
        self.inner.voice.start_dictation(target, device_id)
    }

    pub fn start_voice_dictation(&self, target_chat_id: String) -> Result<(), String> {
        self.start_dictation_target(RuntimeVoiceTarget::Composer(target_chat_id))
    }

    pub fn start_annotation_voice_dictation(&self, target_id: String) -> Result<(), String> {
        self.start_dictation_target(RuntimeVoiceTarget::Annotation(target_id))
    }

    pub fn stop_voice_dictation(&self, flush: bool) {
        self.inner.voice.stop_dictation(flush);
    }

    pub fn shutdown_background_workers(&self) {
        self.cancel_voice_download();
        self.inner.voice.stop_dictation(false);
        let _ = self.inner.acp.shutdown_blocking();
    }
}

pub type VoiceProgressDto = VoiceDownloadProgress;
