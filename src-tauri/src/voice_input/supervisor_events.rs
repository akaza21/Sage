//! Event routing and Tauri emission for `--voice-worker` stdout frames.

use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use sage_voice::{VoiceInputDevice, WorkerEvent};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

const VOICE_INPUT_EVENT: &str = "voice-input";
const VOICE_LEVEL_EVENT: &str = "voice-level";
const MAX_TRANSCRIPT_CHARS: usize = 8192;
const MAX_MESSAGE_CHARS: usize = 320;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VoiceInputPayload<'a> {
    id: &'a str,
    kind: &'a str,
    utterance_id: Option<u64>,
    text: Option<String>,
    message: Option<String>,
    reason: Option<&'a str>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VoiceLevelPayload {
    rms: f32,
}

#[derive(Default)]
pub(crate) struct PendingReplies {
    pub loaded: Option<SyncSender<Result<String, String>>>,
    pub devices: Option<SyncSender<Result<Vec<VoiceInputDevice>, String>>>,
    pub wav: Option<SyncSender<Result<(String, u64), String>>>,
    pub session_ended: Option<(String, SyncSender<()>)>,
}

pub(crate) fn fail_all_pending(pending: &Arc<Mutex<PendingReplies>>) {
    let mut p = pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(tx) = p.loaded.take() {
        let _ = tx.send(Err("Voice worker exited unexpectedly while loading.".into()));
    }
    if let Some(tx) = p.devices.take() {
        let _ = tx.send(Err("Voice worker exited unexpectedly.".into()));
    }
    if let Some(tx) = p.wav.take() {
        let _ = tx.send(Err("Voice worker exited unexpectedly.".into()));
    }
    if let Some((_, tx)) = p.session_ended.take() {
        let _ = tx.send(());
    }
}

pub(crate) fn route_worker_event(
    app: &AppHandle,
    pending: &Arc<Mutex<PendingReplies>>,
    event: WorkerEvent,
) {
    match event {
        WorkerEvent::Loaded { model_id } => {
            if let Some(tx) = lock_pending(pending).loaded.take() {
                let _ = tx.send(Ok(model_id));
            }
        }
        WorkerEvent::Devices { devices } => {
            if let Some(tx) = lock_pending(pending).devices.take() {
                let _ = tx.send(Ok(devices));
            }
        }
        WorkerEvent::TranscribedWav { text, elapsed_ms } => {
            if let Some(tx) = lock_pending(pending).wav.take() {
                let _ = tx.send(Ok((text, elapsed_ms)));
            }
        }
        WorkerEvent::AudioLevel { rms } => {
            let _ = app.emit_to("main", VOICE_LEVEL_EVENT, VoiceLevelPayload { rms });
        }
        WorkerEvent::Partial {
            session_id,
            utterance_id,
            text,
        } => emit_voice(
            app,
            VoiceInputPayload {
                id: &session_id,
                kind: "partial",
                utterance_id: Some(utterance_id),
                text: Some(bounded(&text, MAX_TRANSCRIPT_CHARS)),
                message: None,
                reason: None,
            },
        ),
        WorkerEvent::Final {
            session_id,
            utterance_id,
            text,
        } => emit_voice(
            app,
            VoiceInputPayload {
                id: &session_id,
                kind: "final",
                utterance_id: Some(utterance_id),
                text: Some(bounded(&text, MAX_TRANSCRIPT_CHARS)),
                message: None,
                reason: None,
            },
        ),
        WorkerEvent::SessionEnded { session_id, reason } => {
            emit_voice(
                app,
                VoiceInputPayload {
                    id: &session_id,
                    kind: "ended",
                    utterance_id: None,
                    text: None,
                    message: None,
                    reason: Some(&reason),
                },
            );
            let mut p = lock_pending(pending);
            if p.session_ended
                .as_ref()
                .is_some_and(|(expected, _)| expected == &session_id)
                && let Some((_, tx)) = p.session_ended.take()
            {
                let _ = tx.send(());
            }
        }
        WorkerEvent::Error {
            session_id,
            message,
        } => {
            let bounded_msg = bounded(&message, MAX_MESSAGE_CHARS);
            if let Some(id) = session_id {
                emit_voice(
                    app,
                    VoiceInputPayload {
                        id: &id,
                        kind: "error",
                        utterance_id: None,
                        text: None,
                        message: Some(bounded_msg),
                        reason: None,
                    },
                );
            } else {
                let mut p = lock_pending(pending);
                if let Some(tx) = p.loaded.take() {
                    let _ = tx.send(Err(bounded_msg.clone()));
                }
                if let Some(tx) = p.wav.take() {
                    let _ = tx.send(Err(bounded_msg));
                }
            }
        }
    }
}

fn lock_pending(pending: &Arc<Mutex<PendingReplies>>) -> std::sync::MutexGuard<'_, PendingReplies> {
    pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn emit_voice(app: &AppHandle, payload: VoiceInputPayload<'_>) {
    let _ = app.emit_to("main", VOICE_INPUT_EVENT, payload);
}

fn bounded(value: &str, cap: usize) -> String {
    value.chars().take(cap).collect()
}
