//! Offline local voice dictation powered by NVIDIA Parakeet TDT 0.6B v3 INT8.
//! Manages model/ORT download state, out-of-process `--voice-worker` lifecycle,
//! idle unloading, microphone enumeration/testing, and non-concealed clipboard fallback.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sage_voice::{
    PARAKEET_TDT_V3_DISPLAY_NAME, PARAKEET_TDT_V3_MODEL_ID, VoiceInputDevice, VoicePaths,
    current_ort_runtime_spec, list_input_devices, total_disk_bytes, total_download_bytes,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::settings_store::VoicePreferences;
use crate::state::AppState;

mod clipboard;
mod download;
mod download_http;
mod supervisor;
mod supervisor_events;

pub use download::VoiceDownloadProgress;
pub use supervisor::WorkerRuntimeInfo;

const VOICE_DOWNLOAD_EVENT: &str = "voice-download";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceStatusSnapshot {
    pub supported: bool,
    pub model_id: &'static str,
    pub model_display_name: &'static str,
    pub ready: bool,
    pub downloading: bool,
    pub download_progress: Option<VoiceDownloadProgress>,
    pub download_bytes: u64,
    pub disk_bytes: u64,
    pub installed_bytes: u64,
    pub storage_dir: String,
    pub preferences: VoicePreferences,
    pub runtime: WorkerRuntimeInfo,
}

struct DownloadSlot {
    active: bool,
    cancel: Arc<AtomicBool>,
    last_progress: Option<VoiceDownloadProgress>,
}

impl Default for DownloadSlot {
    fn default() -> Self {
        Self {
            active: false,
            cancel: Arc::new(AtomicBool::new(false)),
            last_progress: None,
        }
    }
}

pub struct VoiceInputState {
    paths: VoicePaths,
    supervisor: supervisor::WorkerSupervisor,
    download: Arc<Mutex<DownloadSlot>>,
}

impl VoiceInputState {
    pub fn new(voice_root: PathBuf) -> Self {
        Self {
            paths: VoicePaths::new(voice_root),
            supervisor: supervisor::WorkerSupervisor::default(),
            download: Arc::new(Mutex::new(DownloadSlot::default())),
        }
    }

    pub(crate) fn status(&self, preferences: VoicePreferences) -> VoiceStatusSnapshot {
        let ort = current_ort_runtime_spec();
        let supported = ort.is_some();
        let ready = ort.is_some_and(|spec| self.paths.is_ready_fast(spec));
        let installed_bytes = ort.map_or(0, |spec| self.paths.installed_bytes(spec));
        let dl = self
            .download
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        VoiceStatusSnapshot {
            supported,
            model_id: PARAKEET_TDT_V3_MODEL_ID,
            model_display_name: PARAKEET_TDT_V3_DISPLAY_NAME,
            ready,
            downloading: dl.active,
            download_progress: dl.last_progress.clone(),
            download_bytes: total_download_bytes(ort),
            disk_bytes: total_disk_bytes(ort),
            installed_bytes,
            storage_dir: self.paths.root().display().to_string(),
            preferences,
            runtime: self.supervisor.runtime_info(),
        }
    }

    pub(crate) fn sweep_idle(&self, app: &AppHandle) {
        let timeout = app
            .try_state::<AppState>()
            .and_then(|state| state.settings.voice_preferences().ok())
            .map_or(VoicePreferences::default().idle_unload_secs, |p| {
                p.idle_unload_secs
            });
        self.sweep_idle_with_timeout(timeout);
    }

    pub(crate) fn sweep_idle_with_timeout(&self, idle_unload_secs: Option<u32>) {
        if self.supervisor.sweep_idle(idle_unload_secs) {
            tracing::info!("unloaded idle offline voice worker");
        }
    }

    pub(crate) fn shutdown(&self) {
        let dl = self
            .download
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        dl.cancel.store(true, Ordering::Relaxed);
        drop(dl);
        self.supervisor.unload_now();
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[tauri::command]
pub async fn get_voice_status(
    voice: State<'_, VoiceInputState>,
    app_state: State<'_, AppState>,
) -> Result<VoiceStatusSnapshot, String> {
    let prefs = app_state
        .settings
        .voice_preferences()
        .map_err(|err| err.to_string())?;
    Ok(voice.status(prefs))
}

#[tauri::command]
pub async fn list_voice_input_devices() -> Result<Vec<VoiceInputDevice>, String> {
    tauri::async_runtime::spawn_blocking(list_input_devices)
        .await
        .map_err(|_| "Failed to enumerate microphones.".to_owned())?
}

#[tauri::command]
pub async fn start_voice_mic_test(app: AppHandle, device_id: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let voice = app.state::<VoiceInputState>();
        let device = device_id.or_else(|| {
            app.try_state::<AppState>()
                .and_then(|s| s.settings.voice_preferences().ok())
                .and_then(|p| p.input_device_id)
        });
        voice.supervisor.start_mic_test(&app, device)
    })
    .await
    .map_err(|_| "Could not start microphone test.".to_owned())?
}

#[tauri::command]
pub async fn stop_voice_mic_test(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<VoiceInputState>().supervisor.stop_mic_test();
    })
    .await
    .map_err(|_| "Could not stop microphone test.".to_owned())
}

#[tauri::command]
pub async fn start_voice_model_download(app: AppHandle) -> Result<(), String> {
    let ort = current_ort_runtime_spec()
        .ok_or_else(|| "Offline voice dictation is not supported on this platform.".to_owned())?;
    let voice = app.state::<VoiceInputState>();
    let paths = voice.paths.clone();
    let download_slot = Arc::clone(&voice.download);

    let cancel = {
        let mut slot = download_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.active {
            return Ok(());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        slot.active = true;
        slot.cancel = Arc::clone(&cancel);
        slot.last_progress = Some(VoiceDownloadProgress {
            stage: "downloading".into(),
            bytes_downloaded: 0,
            total_bytes: sage_voice::total_download_bytes(Some(ort)),
            current_file: None,
            message: Some("Starting offline voice model download…".into()),
        });
        cancel
    };

    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let emit_progress = |progress: VoiceDownloadProgress| {
            {
                let mut slot = download_slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                slot.last_progress = Some(progress.clone());
            }
            let _ = app_handle.emit_to("main", VOICE_DOWNLOAD_EVENT, progress);
        };
        let mut emit = emit_progress;
        let result = download::download_all_artifacts(&paths, ort, &cancel, &mut emit);
        let final_progress = match result {
            Ok(()) => None,
            Err(message) => {
                let stage = if cancel.load(Ordering::Relaxed) {
                    "cancelled"
                } else {
                    "error"
                };
                Some(VoiceDownloadProgress {
                    stage: stage.into(),
                    bytes_downloaded: 0,
                    total_bytes: sage_voice::total_download_bytes(Some(ort)),
                    current_file: None,
                    message: Some(message),
                })
            }
        };
        {
            let mut slot = download_slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.active = false;
            if let Some(progress) = final_progress.clone() {
                slot.last_progress = Some(progress);
            }
        }
        if let Some(progress) = final_progress {
            let _ = app_handle.emit_to("main", VOICE_DOWNLOAD_EVENT, progress);
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn cancel_voice_model_download(voice: State<'_, VoiceInputState>) -> Result<(), String> {
    let slot = voice
        .download
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    slot.cancel.store(true, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
pub async fn delete_voice_model(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let voice = app.state::<VoiceInputState>();
        {
            let mut slot = voice
                .download
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.cancel.store(true, Ordering::Relaxed);
            slot.last_progress = None;
        }
        voice.supervisor.unload_now();
        download::delete_all_artifacts(&voice.paths)
            .map_err(|err| format!("Failed to delete voice model files: {err}"))
    })
    .await
    .map_err(|_| "Could not delete voice model.".to_owned())?
}

#[tauri::command]
pub async fn unload_voice_worker(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<VoiceInputState>().supervisor.unload_now();
    })
    .await
    .map_err(|_| "Could not unload voice worker.".to_owned())
}

#[tauri::command]
pub async fn start_voice_input(app: AppHandle, id: String) -> Result<(), String> {
    if !valid_id(&id) {
        return Err("Invalid voice-input identity.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let voice = app.state::<VoiceInputState>();
        let device_id = app
            .try_state::<AppState>()
            .and_then(|s| s.settings.voice_preferences().ok())
            .and_then(|p| p.input_device_id);
        voice
            .supervisor
            .start_session(&app, &voice.paths, id, device_id)
    })
    .await
    .map_err(|_| "Voice input could not start.".to_owned())?
}

#[tauri::command]
pub async fn seal_voice_utterance(app: AppHandle, id: String) -> Result<(), String> {
    if !valid_id(&id) {
        return Err("Invalid voice-input identity.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<VoiceInputState>()
            .supervisor
            .seal_utterance(&id)
    })
    .await
    .map_err(|_| "Could not seal active voice utterance.".to_owned())?
}

#[tauri::command]
pub async fn stop_voice_input(app: AppHandle, id: String, cancel: bool) -> Result<(), String> {
    if !valid_id(&id) {
        return Err("Invalid voice-input identity.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let voice = app.state::<VoiceInputState>();
        let idle_unload_secs = app
            .try_state::<AppState>()
            .and_then(|s| s.settings.voice_preferences().ok())
            .map_or(VoicePreferences::default().idle_unload_secs, |p| {
                p.idle_unload_secs
            });
        // Zero-loss invariant: even on cancel (Escape/dismiss/blur), flush buffered
        // speech so the frontend can commit or fall back to the system clipboard.
        let flush = !cancel;
        voice.supervisor.stop_session(&id, flush, idle_unload_secs)
    })
    .await
    .map_err(|_| "Voice input could not stop.".to_owned())?
}

#[tauri::command]
pub async fn write_voice_clipboard_fallback(app: AppHandle, text: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || clipboard::write_plain_text(&app, &text))
        .await
        .map_err(|_| "Clipboard fallback could not complete.".to_owned())?
}

#[tauri::command]
pub async fn read_terminal_clipboard_text(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || clipboard::read_plain_text(&app))
        .await
        .map_err(|_| "Clipboard read could not complete.".to_owned())?
}

#[cfg(test)]
mod tests;
