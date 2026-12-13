//! Out-of-process `sage-voice` model downloader and `--voice-worker` dictation controller.
//!
//! Zero RAM / zero child processes at startup; spawns `--voice-worker` only while dictating.

use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sage_voice::{
    VOICE_WORKER_ARG, VoiceDownloadProgress, VoiceInputDevice, VoicePaths, WorkerCommand,
    WorkerEvent, current_ort_runtime_spec, delete_all_artifacts, download_all_artifacts,
    list_input_devices, read_frame, write_frame,
};
use tokio::sync::broadcast;

use super::BackendEvent;

struct ActiveDictation {
    session_id: String,
    target_chat_id: String,
    child: Child,
    stdin: ChildStdin,
}

pub(super) struct VoiceManager {
    voice_root: PathBuf,
    events: broadcast::Sender<BackendEvent>,
    download_cancel: Mutex<Option<Arc<AtomicBool>>>,
    dictation: Mutex<Option<ActiveDictation>>,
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
        }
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
        self.download_cancel
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    pub(super) fn active_dictation_chat_id(&self) -> Option<String> {
        self.dictation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|d| d.target_chat_id.clone())
    }

    pub(super) fn list_devices(&self) -> Vec<VoiceInputDevice> {
        list_input_devices().unwrap_or_default()
    }

    pub(super) fn start_download(self: &Arc<Self>) -> Result<(), String> {
        let ort = current_ort_runtime_spec()
            .ok_or_else(|| "Voice dictation is not supported on this platform.".to_owned())?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut slot = self
                .download_cancel
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                *mgr.download_cancel
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                let _ = mgr.events.send(BackendEvent::VoiceDownloadFinished(res));
            })
            .map_err(|err| format!("Failed to start download thread: {err}"))?;
        Ok(())
    }

    pub(super) fn cancel_download(&self) {
        if let Some(flag) = self
            .download_cancel
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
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
        target_chat_id: String,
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

        *self
            .dictation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ActiveDictation {
            session_id: session_id.clone(),
            target_chat_id: target_chat_id.clone(),
            child,
            stdin,
        });

        let mgr = Arc::clone(self);
        std::thread::Builder::new()
            .name("sage-voice-reader".into())
            .spawn(move || {
                let mut last_error: Option<String> = None;
                while let Ok(Some(event)) = read_frame::<WorkerEvent>(&mut stdout) {
                    match event {
                        WorkerEvent::Partial { text, .. } => {
                            let _ = mgr.events.send(BackendEvent::VoiceDictationEvent {
                                target_chat_id: target_chat_id.clone(),
                                text,
                                is_final: false,
                            });
                        }
                        WorkerEvent::Final { text, .. } => {
                            let _ = mgr.events.send(BackendEvent::VoiceDictationEvent {
                                target_chat_id: target_chat_id.clone(),
                                text,
                                is_final: true,
                            });
                        }
                        WorkerEvent::Error { message, .. } => {
                            last_error = Some(message);
                        }
                        WorkerEvent::SessionEnded { .. } => break,
                        WorkerEvent::Loaded { .. }
                        | WorkerEvent::Devices { .. }
                        | WorkerEvent::AudioLevel { .. } => {}
                    }
                }
                let mut slot = mgr
                    .dictation
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let active = self
            .dictation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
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

    pub fn start_voice_dictation(&self, target_chat_id: String) -> Result<(), String> {
        let device_id = self
            .inner
            .settings
            .voice_preferences()
            .ok()
            .and_then(|p| p.input_device_id);
        self.inner.voice.start_dictation(target_chat_id, device_id)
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
