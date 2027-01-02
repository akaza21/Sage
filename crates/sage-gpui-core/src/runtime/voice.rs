//! Out-of-process `sage-voice` model downloader and `--voice-worker` dictation controller (`#1441`).
//!
//! Zero RAM / zero child processes at startup; spawns `--voice-worker` for the first dictation and
//! keeps it, with its model loaded, for the idle time chosen in Settings.

#[path = "voice_telemetry.rs"]
mod telemetry;
#[path = "voice_worker.rs"]
mod worker;
#[path = "voice_worker_events.rs"]
mod worker_events;

use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sage_voice::{
    VOICE_WORKER_ARG, VoiceDownloadProgress, VoiceInputDevice, VoiceModel, VoicePaths,
    WorkerCommand, current_ort_runtime_spec, download_model, list_input_devices,
    preflight_microphone_permission, query_microphone_permission, request_microphone_permission,
    write_frame,
};
use sage_workbench_store::VoicePreferences;
use tokio::sync::broadcast;

use self::telemetry::LiveVoiceTelemetry;
pub(crate) use self::telemetry::VoiceLiveSnapshot;
use self::worker::{IdleWorker, Worker};
use super::{BackendEvent, RuntimeEvent};

const ANNOTATION_VOICE_WIRE_PREFIX: &str = "\x1fannotation:";
const FLUSH_LIMIT: Duration = Duration::from_millis(1_800);
const CANCEL_LIMIT: Duration = Duration::from_millis(300);

pub(super) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    lock(mutex)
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

fn launch_worker_process() -> Result<Child, String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("Could not resolve Sage executable: {err}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg(VOICE_WORKER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    sage_process::spawn::spawn_std(&mut cmd)
        .map_err(|err| format!("Could not launch sage-voice worker: {err}"))
}

pub(super) struct VoiceManager {
    voice_root: PathBuf,
    events: broadcast::Sender<RuntimeEvent>,
    pub(super) download_cancel: Mutex<Option<(String, Arc<AtomicBool>)>>,
    dictation: Mutex<Option<ActiveDictation>>,
    ending: Mutex<HashMap<String, Worker>>,
    idle: Mutex<IdleWorker>,
    idle_changed: Condvar,
    telemetry: Mutex<LiveVoiceTelemetry>,
    pre_dictation_draft: Mutex<Option<(String, String)>>,
    pub(super) shutting_down: AtomicBool,
    startup_maintenance_done: AtomicBool,
}

impl VoiceManager {
    pub(super) fn new(
        profile_dir: &std::path::Path,
        events: broadcast::Sender<RuntimeEvent>,
    ) -> Self {
        let voice_root = profile_dir.join("voice");
        Self {
            voice_root,
            events,
            download_cancel: Mutex::new(None),
            dictation: Mutex::new(None),
            ending: Mutex::default(),
            idle: Mutex::default(),
            idle_changed: Condvar::new(),
            telemetry: Mutex::new(LiveVoiceTelemetry::default()),
            pre_dictation_draft: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            startup_maintenance_done: AtomicBool::new(false),
        }
    }

    /// Defers optional Parakeet feature reuse off the critical startup path (`#1435`).
    pub(super) fn run_deferred_startup_maintenance(&self) {
        if self
            .startup_maintenance_done
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            VoicePaths::new(self.voice_root.clone(), None).reuse_features_beside_parakeet();
        }
    }

    pub(super) fn live_snapshot(&self) -> VoiceLiveSnapshot {
        lock_or_recover(&self.telemetry).snapshot()
    }

    pub(super) fn has_active_worker(&self) -> bool {
        lock_or_recover(&self.dictation).is_some()
    }

    pub(super) fn loaded_model_id(&self) -> Option<String> {
        if let Some(id) = lock_or_recover(&self.dictation)
            .as_ref()
            .and_then(|d| d.worker.as_ref())
            .and_then(|w| w.loaded_model_id.clone())
        {
            return Some(id);
        }
        lock_or_recover(&self.idle).loaded_model_id()
    }

    pub(super) fn paths(&self, preferences: &VoicePreferences) -> VoicePaths {
        let shared = preferences.model_folder.as_ref().map(PathBuf::from);
        VoicePaths::new(self.voice_root.clone(), shared)
    }

    /// Starts or deduplicates an in-flight download for `model` (`#1441`).
    pub(super) fn start_download(
        self: &Arc<Self>,
        paths: VoicePaths,
        model: VoiceModel,
    ) -> Result<(), String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Sage is shutting down.".into());
        }
        let ort = current_ort_runtime_spec()
            .ok_or_else(|| "Voice dictation is not supported on this platform.".to_owned())?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut slot = lock_or_recover(&self.download_cancel);
            if let Some((active_id, _)) = slot.as_ref() {
                if active_id == model.id {
                    return Ok(());
                }
                return Err("Another voice model download is already in progress.".into());
            }
            *slot = Some((model.id.to_owned(), Arc::clone(&cancel)));
        }

        self.free_idle_worker();
        let mgr = Arc::clone(self);
        std::thread::Builder::new()
            .name("sage-voice-download".into())
            .spawn(move || {
                let ev = mgr.events.clone();
                let res = download_model(&paths, &model, ort, &cancel, |progress| {
                    let _ = ev.send(RuntimeEvent::Local(BackendEvent::VoiceProgress(progress)));
                })
                .map_err(|err| err.to_string());
                *lock_or_recover(&mgr.download_cancel) = None;
                let _ = mgr
                    .events
                    .send(RuntimeEvent::Local(BackendEvent::VoiceDownloadFinished(
                        res,
                    )));
            })
            .map_err(|err| {
                *lock_or_recover(&self.download_cancel) = None;
                format!("Could not start download thread: {err}")
            })?;
        Ok(())
    }

    pub(super) fn start_dictation(
        self: &Arc<Self>,
        target: RuntimeVoiceTarget,
        preferences: VoicePreferences,
    ) -> Result<String, String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("Sage is shutting down.".into());
        }
        self.run_deferred_startup_maintenance();
        let ort = current_ort_runtime_spec()
            .ok_or_else(|| "Voice dictation is not supported on this platform.".to_owned())?;
        let paths = self.paths(&preferences);
        let chosen = preferences.selected_model;
        let device_id = preferences.input_device_id;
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
                let model = VoiceModel::to_use(&chosen, |model| paths.is_ready_fast(ort, model));
                if !mgr.is_dictating_in(&session_id) || mgr.shutting_down.load(Ordering::Acquire) {
                    return;
                }
                let launched = match model {
                    Some(model) => mgr.start_worker(&paths, ort, model, &session_id, device_id),
                    None => Err("No voice model is ready.".to_owned()),
                };
                let mut stdout = match mgr.admit_worker(&session_id, launched) {
                    Ok(Some(stdout)) => stdout,
                    Ok(None) => return,
                    Err(_) if model.is_none() => {
                        let missing = BackendEvent::VoiceModelMissing { session_id };
                        let _ = mgr.events.send(RuntimeEvent::Local(missing));
                        return;
                    }
                    Err(error) => {
                        mgr.send_ended(session_id, Some(error));
                        return;
                    }
                };
                let (error, ended) = mgr.forward_worker_events(&mut stdout, &session_id, &wire_key);
                let is_reusable =
                    ended && error.is_none() && !mgr.shutting_down.load(Ordering::Acquire);
                if let Some(mut worker) = mgr.take_worker_of(&session_id) {
                    if is_reusable {
                        mgr.keep_idle(session_id.clone(), worker, stdout);
                    } else {
                        worker.shutdown_gracefully();
                    }
                }
                mgr.send_ended(session_id.clone(), error);
                mgr.free_after_idle_time(&session_id);
            })
            .map_err(|err| {
                self.stop_dictation(false);
                format!("Could not start voice dictation: {err}")
            })?;
        Ok(started)
    }

    fn send_ended(&self, session_id: String, error: Option<String>) {
        let _ = self
            .events
            .send(RuntimeEvent::Local(BackendEvent::VoiceDictationEnded {
                session_id,
                error,
            }));
    }

    fn admit_worker(
        &self,
        session_id: &str,
        launched: Result<(Worker, ChildStdout), String>,
    ) -> Result<Option<ChildStdout>, String> {
        let mut slot = lock_or_recover(&self.dictation);
        let cancelled = self.shutting_down.load(Ordering::Acquire)
            || slot
                .as_ref()
                .is_none_or(|active| active.session_id != session_id);
        if cancelled {
            drop(slot);
            if let Ok((mut worker, _)) = launched {
                worker.shutdown_gracefully();
            }
            return Ok(None);
        }
        let Some(active) = slot.as_mut() else {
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

    pub(super) fn stop_dictation(self: &Arc<Self>, flush: bool) {
        if !flush {
            *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
        }
        let Some(ActiveDictation { session_id, worker }) = lock_or_recover(&self.dictation).take()
        else {
            return;
        };
        let Some(worker) = worker else {
            *lock_or_recover(&self.telemetry) = LiveVoiceTelemetry::default();
            self.send_ended(session_id, None);
            return;
        };
        let stop = WorkerCommand::StopSession {
            session_id: session_id.clone(),
            flush,
        };
        let mut ending = lock_or_recover(&self.ending);
        let worker = ending.entry(session_id.clone()).or_insert(worker);
        let _ = write_frame(&mut worker.stdin, &stop);
        drop(ending);
        let manager = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("sage-voice-reap".into())
            .spawn(move || {
                std::thread::sleep(if flush { FLUSH_LIMIT } else { CANCEL_LIMIT });
                let late = lock_or_recover(&manager.ending).remove(&session_id);
                if let Some(mut late) = late {
                    late.shutdown_gracefully();
                }
            });
    }
}

impl super::BackendRuntime {
    pub fn voice_may_start(&self) -> bool {
        let preferences = self.settings().voice_preferences().unwrap_or_default();
        if preferences.model_folder.is_some() {
            return true;
        }
        let paths = self.inner.voice.paths(&preferences);
        current_ort_runtime_spec().is_some_and(|ort| {
            let chosen = &preferences.selected_model;
            VoiceModel::to_use(chosen, |model| paths.is_ready_fast(ort, model)).is_some()
        })
    }

    pub fn voice_paths(&self, preferences: &VoicePreferences) -> VoicePaths {
        self.inner.voice.paths(preferences)
    }

    pub fn has_active_voice_worker(&self) -> bool {
        self.inner.voice.has_active_worker()
    }

    /// Releases any idle voice worker holding a model in RAM without touching active dictation (`#1441`).
    pub fn release_idle_voice_worker(&self) {
        self.inner.voice.free_idle_worker();
    }

    /// Returns the loaded voice model ID if a worker currently holds a model in RAM (`#1441`).
    pub fn voice_loaded_model_id(&self) -> Option<String> {
        self.inner.voice.loaded_model_id()
    }

    pub fn encode_annotation_voice_wire_key(target_id: &str) -> String {
        format!("{ANNOTATION_VOICE_WIRE_PREFIX}{target_id}")
    }

    pub fn decode_annotation_voice_wire_key(raw: &str) -> Option<&str> {
        raw.strip_prefix(ANNOTATION_VOICE_WIRE_PREFIX)
    }

    pub(crate) fn voice_live_snapshot(&self) -> VoiceLiveSnapshot {
        self.inner.voice.live_snapshot()
    }

    pub(crate) fn set_voice_pre_dictation_draft(&self, draft: Option<(String, String)>) {
        *lock_or_recover(&self.inner.voice.pre_dictation_draft) = draft;
    }

    pub fn has_voice_pre_dictation_draft(&self, chat_key: &str) -> bool {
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

    pub fn start_voice_download(&self, model: VoiceModel) -> AppResult<()> {
        let prefs = self.settings().voice_preferences().unwrap_or_default();
        let voice = &self.inner.voice;
        let res = voice.start_download(voice.paths(&prefs), model);
        res.map_err(AppError::InvalidRequest)
    }

    pub fn cancel_voice_download(&self) {
        if let Some((_, flag)) = lock_or_recover(&self.inner.voice.download_cancel).as_ref() {
            flag.store(true, Ordering::Release);
        }
    }

    fn start_dictation_target(&self, target: RuntimeVoiceTarget) -> AppResult<String> {
        let prefs = self.settings().voice_preferences().unwrap_or_default();
        self.set_voice_idle_unload(prefs.idle_unload_secs);
        let res = self.inner.voice.start_dictation(target, prefs);
        res.map_err(AppError::InvalidRequest)
    }

    pub fn set_voice_idle_unload(&self, seconds: Option<u32>) {
        self.inner.voice.set_idle_time(seconds);
    }

    pub fn start_voice_dictation(&self, target_chat_id: String) -> AppResult<String> {
        self.start_dictation_target(RuntimeVoiceTarget::Composer(target_chat_id))
    }

    pub fn start_annotation_voice_dictation(&self, target_id: String) -> AppResult<String> {
        self.start_dictation_target(RuntimeVoiceTarget::Annotation(target_id))
    }

    pub fn stop_voice_dictation(&self, flush: bool) {
        self.inner.voice.stop_dictation(flush);
    }
}

pub type VoiceProgressDto = VoiceDownloadProgress;
