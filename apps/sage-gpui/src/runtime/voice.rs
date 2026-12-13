//! Out-of-process `sage-voice` model downloader and `--voice-worker` dictation controller.
//!
//! Zero RAM / zero child processes at startup; spawns `--voice-worker` only while dictating.

use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use sage_voice::{
    VOICE_WORKER_ARG, VoiceDownloadProgress, VoiceInputDevice, VoicePaths, WorkerCommand,
    WorkerEvent, current_ort_runtime_spec, delete_all_artifacts, download_all_artifacts,
    list_input_devices, read_frame, write_frame,
};
use tokio::sync::broadcast;

use super::BackendEvent;

const SPEAKING_RMS_THRESHOLD: f32 = 0.015;
const WAVEFORM_BARS: usize = 12;
const ANNOTATION_VOICE_WIRE_PREFIX: &str = "\x1fannotation:";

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

#[derive(Debug, Clone, Default)]
struct LiveVoiceTelemetry {
    session_id: Option<String>,
    model_loaded: bool,
    rms: f32,
    speaking: bool,
    level_bars: [f32; WAVEFORM_BARS],
    started_at: Option<Instant>,
}

struct ActiveDictation {
    session_id: String,
    target: RuntimeVoiceTarget,
    child: Child,
    stdin: ChildStdin,
}

pub(super) struct VoiceManager {
    voice_root: PathBuf,
    events: broadcast::Sender<BackendEvent>,
    download_cancel: Mutex<Option<Arc<AtomicBool>>>,
    dictation: Mutex<Option<ActiveDictation>>,
    telemetry: Mutex<LiveVoiceTelemetry>,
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
        }
    }

    pub(super) fn live_snapshot(&self) -> (bool, f32, bool, [f32; WAVEFORM_BARS], Option<Instant>) {
        let t = lock_or_recover(&self.telemetry);
        (
            t.model_loaded,
            t.rms,
            t.speaking,
            t.level_bars,
            t.started_at,
        )
    }

    pub(super) fn paths(&self) -> VoicePaths {
        VoicePaths::new(self.voice_root.clone())
    }

    pub(super) fn is_ready(&self) -> bool {
        let Some(ort) = current_ort_runtime_spec() else {
            return false;
        };
        self.paths().is_ready_fast(ort)
    }

    pub(super) fn is_downloading(&self) -> bool {
        lock_or_recover(&self.download_cancel).is_some()
    }

    pub(super) fn active_dictation_chat_id(&self) -> Option<String> {
        lock_or_recover(&self.dictation)
            .as_ref()
            .and_then(|d| match &d.target {
                RuntimeVoiceTarget::Composer(chat_key) => Some(chat_key.clone()),
                RuntimeVoiceTarget::Annotation(_) => None,
            })
    }

    pub(super) fn active_annotation_target_id(&self) -> Option<String> {
        lock_or_recover(&self.dictation)
            .as_ref()
            .and_then(|d| match &d.target {
                RuntimeVoiceTarget::Annotation(target_id) => Some(target_id.clone()),
                RuntimeVoiceTarget::Composer(_) => None,
            })
    }

    pub(super) fn list_devices(&self) -> Vec<VoiceInputDevice> {
        list_input_devices().unwrap_or_default()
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

    pub(super) fn cancel_download(&self) {
        if let Some(flag) = lock_or_recover(&self.download_cancel).as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn delete_models(&self) -> Result<(), String> {
        self.cancel_download();
        self.stop_dictation(false);
        delete_all_artifacts(&self.paths())
            .map_err(|err| format!("Failed to remove voice models: {err}"))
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
        self.stop_dictation(false);

        let exe = std::env::current_exe()
            .map_err(|err| format!("Failed to resolve Sage executable: {err}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg(VOICE_WORKER_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(sage_process::console::CREATION_FLAGS);
        }
        let mut child = cmd
            .spawn()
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
        write_frame(
            &mut stdin,
            &WorkerCommand::Load {
                model_dir: paths.model_dir(),
                ort_lib_path: paths.ort_library_path(ort),
            },
        )
        .map_err(|err| format!("Failed to load voice model: {err}"))?;
        write_frame(
            &mut stdin,
            &WorkerCommand::StartSession {
                session_id: session_id.clone(),
                device_id,
            },
        )
        .map_err(|err| format!("Failed to start voice capture: {err}"))?;

        let wire_key = target.wire_key();
        *lock_or_recover(&self.dictation) = Some(ActiveDictation {
            session_id: session_id.clone(),
            target,
            child,
            stdin,
        });
        *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry {
            session_id: Some(session_id.clone()),
            model_loaded: false,
            rms: 0.0,
            speaking: false,
            level_bars: [0.0; WAVEFORM_BARS],
            started_at: Some(Instant::now()),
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
                            let clamped = if rms.is_finite() { rms.max(0.0) } else { 0.0 };
                            let bar = (clamped * 12.0).sqrt().clamp(0.0, 1.0);
                            let mut t = lock_or_recover(&mgr.telemetry);
                            if t.session_id.as_deref() == Some(session_id.as_str()) {
                                t.model_loaded = true;
                                t.rms = clamped;
                                t.speaking = clamped >= SPEAKING_RMS_THRESHOLD;
                                t.level_bars.copy_within(1.., 0);
                                t.level_bars[WAVEFORM_BARS - 1] = bar;
                            }
                        }
                        WorkerEvent::Partial { text, .. } => {
                            let _ = mgr.events.send(BackendEvent::VoiceDictationEvent {
                                target_chat_id: wire_key.clone(),
                                text,
                                is_final: false,
                            });
                        }
                        WorkerEvent::Final { text, .. } => {
                            let _ = mgr.events.send(BackendEvent::VoiceDictationEvent {
                                target_chat_id: wire_key.clone(),
                                text,
                                is_final: true,
                            });
                        }
                        WorkerEvent::Error { message, .. } => {
                            last_error = Some(message);
                        }
                        WorkerEvent::SessionEnded { .. } => break,
                        WorkerEvent::Devices { .. } => {}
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
        *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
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
            let _ = std::thread::Builder::new()
                .name("sage-voice-reap".into())
                .spawn(move || {
                    for _ in 0..20 {
                        if active.child.try_wait().ok().flatten().is_some() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    let _ = active.child.kill();
                    let _ = active.child.wait();
                });
        }
    }

    pub(super) fn shutdown(&self) {
        self.cancel_download();
        self.stop_dictation(false);
    }
}

impl super::BackendRuntime {
    pub fn voice_is_ready(&self) -> bool {
        self.inner.voice.is_ready()
    }

    pub fn voice_is_downloading(&self) -> bool {
        self.inner.voice.is_downloading()
    }

    pub fn voice_active_chat_id(&self) -> Option<String> {
        self.inner.voice.active_dictation_chat_id()
    }

    pub fn voice_active_annotation_id(&self) -> Option<String> {
        self.inner.voice.active_annotation_target_id()
    }

    /// Canonical wire key encoding for `VoiceTarget::Annotation`.
    pub fn encode_annotation_voice_wire_key(target_id: &str) -> String {
        format!("{ANNOTATION_VOICE_WIRE_PREFIX}{target_id}")
    }

    /// Decodes a wire key back into an annotation target ID if prefixed as annotation voice.
    pub fn decode_annotation_voice_wire_key(raw: &str) -> Option<&str> {
        raw.strip_prefix(ANNOTATION_VOICE_WIRE_PREFIX)
    }

    /// Returns `(model_loaded, rms, speaking, level_bars, started_at)` for live dictation UI.
    pub fn voice_live_snapshot(&self) -> (bool, f32, bool, [f32; 12], Option<Instant>) {
        self.inner.voice.live_snapshot()
    }

    pub fn voice_input_devices(&self) -> Vec<VoiceInputDevice> {
        self.inner.voice.list_devices()
    }

    pub fn start_voice_download(&self) -> Result<(), String> {
        self.inner.voice.start_download()
    }

    pub fn cancel_voice_download(&self) {
        self.inner.voice.cancel_download();
    }

    pub fn delete_voice_models(&self) -> Result<(), String> {
        self.inner.voice.delete_models()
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
        self.inner.voice.shutdown();
        let _ = self.inner.acp.shutdown_blocking();
    }
}

pub type VoiceProgressDto = VoiceDownloadProgress;
