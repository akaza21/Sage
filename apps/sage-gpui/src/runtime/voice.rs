//! Out-of-process `sage-voice` model downloader and `--voice-worker` dictation controller.
//!
//! Zero RAM / zero child processes at startup; spawns `--voice-worker` only while dictating.

use std::collections::VecDeque;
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
pub(crate) const WAVEFORM_HISTORY_LEN: usize = 96;
const ANNOTATION_VOICE_WIRE_PREFIX: &str = "\x1fannotation:";

/// Live voice capture telemetry snapshot consumed by Composer and Annotation waveform views.
#[derive(Debug, Clone)]
pub(crate) struct VoiceLiveSnapshot {
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub waveform_samples: Vec<f32>,
    pub started_at: Option<Instant>,
}

fn normalize_waveform_sample(rms: f32, prev: f32) -> f32 {
    let clamped = if rms.is_finite() { rms.max(0.0) } else { 0.0 };
    let raw = if clamped < 0.004 {
        0.0
    } else {
        ((clamped - 0.004) * 14.0).sqrt().clamp(0.0, 1.0)
    };
    let weight = if raw >= prev { 0.75 } else { 0.55 };
    (prev * (1.0 - weight) + raw * weight).clamp(0.0, 1.0)
}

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

#[derive(Debug, Clone)]
struct LiveVoiceTelemetry {
    session_id: Option<String>,
    model_loaded: bool,
    rms: f32,
    speaking: bool,
    waveform_samples: VecDeque<f32>,
    started_at: Option<Instant>,
}

impl Default for LiveVoiceTelemetry {
    fn default() -> Self {
        Self {
            session_id: None,
            model_loaded: false,
            rms: 0.0,
            speaking: false,
            waveform_samples: VecDeque::from(vec![0.0; WAVEFORM_HISTORY_LEN]),
            started_at: None,
        }
    }
}

impl LiveVoiceTelemetry {
    fn push_audio_level(&mut self, rms: f32) {
        let clamped = if rms.is_finite() { rms.max(0.0) } else { 0.0 };
        let prev = self.waveform_samples.back().copied().unwrap_or(0.0);
        let sample = normalize_waveform_sample(clamped, prev);
        self.model_loaded = true;
        self.rms = clamped;
        self.speaking = clamped >= SPEAKING_RMS_THRESHOLD;
        if self.waveform_samples.len() >= WAVEFORM_HISTORY_LEN {
            self.waveform_samples.pop_front();
        }
        self.waveform_samples.push_back(sample);
    }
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
        let t = lock_or_recover(&self.telemetry);
        VoiceLiveSnapshot {
            model_loaded: t.model_loaded,
            rms: t.rms,
            speaking: t.speaking,
            waveform_samples: t.waveform_samples.iter().copied().collect(),
            started_at: t.started_at,
        }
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
}

impl super::BackendRuntime {
    pub fn voice_is_ready(&self) -> bool {
        current_ort_runtime_spec().is_some_and(|ort| self.inner.voice.paths().is_ready_fast(ort))
    }

    pub fn voice_is_downloading(&self) -> bool {
        lock_or_recover(&self.inner.voice.download_cancel).is_some()
    }

    pub fn voice_active_chat_id(&self) -> Option<String> {
        lock_or_recover(&self.inner.voice.dictation)
            .as_ref()
            .and_then(|d| match &d.target {
                RuntimeVoiceTarget::Composer(key) => Some(key.clone()),
                RuntimeVoiceTarget::Annotation(_) => None,
            })
    }

    pub fn voice_active_annotation_id(&self) -> Option<String> {
        lock_or_recover(&self.inner.voice.dictation)
            .as_ref()
            .and_then(|d| match &d.target {
                RuntimeVoiceTarget::Annotation(id) => Some(id.clone()),
                RuntimeVoiceTarget::Composer(_) => None,
            })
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
