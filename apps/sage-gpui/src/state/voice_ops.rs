//! Reactive voice dictation lifecycle, typed `VoiceTarget` routing (`Composer` vs `Annotation`),
//! transcript concatenation, and `Stop & Insert` / `Cancel` ops over the single `sage-voice` worker.

use std::time::Instant;

use gpui::Context;

use super::{SettingsSection, WorkbenchState};
use crate::runtime::BackendRuntime;

const MISSING_VOICE_MODELS_TOAST: &str =
    "Download offline voice models in Settings -> Voice to enable dictation.";

/// Typed destination for the single out-of-process `sage-voice` dictation worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceTarget {
    Composer { chat_key: String },
    Annotation { target_id: String },
}

impl VoiceTarget {
    /// Encodes this target into the canonical wire key carried by `BackendEvent::VoiceDictationEvent`.
    pub fn to_wire_key(&self) -> String {
        match self {
            Self::Composer { chat_key } => chat_key.clone(),
            Self::Annotation { target_id } => {
                BackendRuntime::encode_annotation_voice_wire_key(target_id)
            }
        }
    }

    /// Decodes a `BackendEvent::VoiceDictationEvent` wire key back into its typed `VoiceTarget`.
    pub fn from_wire_key(raw: &str) -> Self {
        match BackendRuntime::decode_annotation_voice_wire_key(raw) {
            Some(target_id) => Self::Annotation {
                target_id: target_id.to_owned(),
            },
            None => Self::Composer {
                chat_key: raw.to_owned(),
            },
        }
    }

    pub fn target_id(&self) -> &str {
        match self {
            Self::Composer { chat_key } => chat_key.as_str(),
            Self::Annotation { target_id } => target_id.as_str(),
        }
    }

    pub const fn is_annotation(&self) -> bool {
        matches!(self, Self::Annotation { .. })
    }
}

/// Live voice dictation telemetry snapshot rendered inside the Composer speaking banner.
#[derive(Debug, Clone, Default)]
pub struct VoiceLiveMetrics {
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub level_bars: [f32; 12],
    pub elapsed_secs: u64,
}

/// Live dictation snapshot for the Annotation Composer (waveform, elapsed time, interim text,
/// and queued final transcript isolated strictly from Composer drafts).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnnotationVoiceSnapshot {
    pub active: bool,
    pub target_id: Option<String>,
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub level_bars: [f32; 12],
    pub elapsed_secs: u64,
    pub interim_text: String,
    pub pending_insert: Option<String>,
}

/// Isolated annotation-target voice dictation state held on `WorkbenchState`.
#[derive(Debug, Clone, Default)]
pub struct AnnotationVoiceState {
    pub active_target_id: Option<String>,
    pub interim_text: String,
    pub pending_insert: Option<(String, String)>,
    pub started_at: Option<Instant>,
    pub(super) last_partial: Option<(String, String)>,
    pub(super) flush_on_stop: bool,
}

/// Joins a dictated utterance cleanly onto an existing draft without double spaces.
pub fn append_voice_transcript(existing: &str, spoken: &str) -> String {
    let spoken = spoken.trim();
    if spoken.is_empty() {
        return existing.to_owned();
    }
    if existing.trim().is_empty() {
        spoken.to_owned()
    } else if existing.ends_with(char::is_whitespace) {
        format!("{existing}{spoken}")
    } else {
        format!("{existing} {spoken}")
    }
}

impl WorkbenchState {
    /// Returns the currently active dictation target across Composer and Annotation surfaces.
    pub fn active_voice_target(&self) -> Option<VoiceTarget> {
        if let Some(target_id) = self.annotation_voice.active_target_id.clone() {
            return Some(VoiceTarget::Annotation { target_id });
        }
        self.voice_state
            .dictating_chat_id
            .clone()
            .map(|chat_key| VoiceTarget::Composer { chat_key })
    }

    /// Returns live voice capture telemetry (`model_loaded`, `rms`, `speaking`, 12 waveform bars,
    /// and elapsed recording seconds) for the active Composer dictation session.
    pub fn voice_live_metrics(&self) -> VoiceLiveMetrics {
        let (model_loaded, rms, speaking, level_bars, rt_started) =
            self.runtime.voice_live_snapshot();
        let elapsed_secs = self
            .voice_started_at
            .or(rt_started)
            .map_or(0, |t| t.elapsed().as_secs());
        VoiceLiveMetrics {
            model_loaded,
            rms,
            speaking,
            level_bars,
            elapsed_secs,
        }
    }

    /// Returns live voice capture telemetry and interim/final transcript state for an Annotation
    /// target. Strictly returns `active = false` while Composer dictation is running.
    pub fn annotation_voice_snapshot(&self, target_id: Option<&str>) -> AnnotationVoiceSnapshot {
        let active_matches = match (self.annotation_voice.active_target_id.as_deref(), target_id) {
            (Some(active), Some(req)) => active == req,
            (Some(_), None) => true,
            (None, _) => false,
        };
        let pending_insert = match (&self.annotation_voice.pending_insert, target_id) {
            (Some((tid, text)), Some(req)) if tid == req => Some(text.clone()),
            (Some((_, text)), None) => Some(text.clone()),
            _ => None,
        };
        if !active_matches {
            return AnnotationVoiceSnapshot {
                active: false,
                target_id: target_id.map(str::to_owned),
                pending_insert,
                ..AnnotationVoiceSnapshot::default()
            };
        }
        let (model_loaded, rms, speaking, level_bars, rt_started) =
            self.runtime.voice_live_snapshot();
        let elapsed_secs = self
            .annotation_voice
            .started_at
            .or(rt_started)
            .map_or(0, |t| t.elapsed().as_secs());
        AnnotationVoiceSnapshot {
            active: true,
            target_id: self.annotation_voice.active_target_id.clone(),
            model_loaded,
            rms,
            speaking,
            level_bars,
            elapsed_secs,
            interim_text: self.annotation_voice.interim_text.clone(),
            pending_insert,
        }
    }

    /// Unified entry point for starting or toggling voice dictation for any `VoiceTarget`.
    pub fn start_voice_dictation_for(&mut self, target: VoiceTarget, cx: &mut Context<Self>) {
        match target {
            VoiceTarget::Composer { chat_key } => {
                self.start_or_toggle_voice_dictation(chat_key, cx);
            }
            VoiceTarget::Annotation { target_id } => {
                self.start_annotation_voice_dictation(target_id, cx);
            }
        }
    }

    /// Starts live offline voice dictation for Composer `chat_key`, stops & inserts if already
    /// active, or deep-links straight to `Settings -> Voice` if models are not ready yet.
    pub fn start_or_toggle_voice_dictation(&mut self, chat_key: String, cx: &mut Context<Self>) {
        if self.voice_state.dictating_chat_id.is_some() {
            self.stop_voice_dictation_with_mode(true, cx);
            return;
        }
        if self.annotation_voice.active_target_id.is_some() {
            self.cancel_annotation_voice_dictation(cx);
        }
        if !self.ensure_voice_models_ready(cx) {
            return;
        }
        match self.runtime.start_voice_dictation(chat_key.clone()) {
            Ok(()) => {
                self.voice_state.dictating_chat_id = Some(chat_key);
                self.voice_state.partial_text.clear();
                self.voice_started_at = Some(Instant::now());
                self.voice_last_partial = None;
                self.voice_flush_on_stop = true;
                cx.notify();
            }
            Err(err) => {
                self.push_toast(err, true);
                cx.notify();
            }
        }
    }

    /// Ends active Composer dictation: `flush = true` (`Stop & Insert`) flushes final audio into
    /// the composer draft; `flush = false` (`Cancel`) discards any unfinalized partial text.
    pub fn stop_voice_dictation_with_mode(&mut self, flush: bool, cx: &mut Context<Self>) {
        self.voice_flush_on_stop = flush;
        if !flush {
            self.voice_last_partial = None;
            self.voice_dictation_insert = None;
            self.voice_state.partial_text.clear();
        }
        self.voice_state.dictating_chat_id = None;
        self.voice_started_at = None;
        self.runtime.stop_voice_dictation(flush);
        cx.notify();
    }

    /// Starts live offline voice dictation for an Annotation composer (`VoiceTarget::Annotation`),
    /// toggling off with flush if already recording for the same `target_id`, or deep-linking to
    /// `Settings -> Voice` if offline models are not downloaded yet.
    pub fn start_annotation_voice_dictation(&mut self, target_id: String, cx: &mut Context<Self>) {
        if self.annotation_voice.active_target_id.as_deref() == Some(target_id.as_str()) {
            self.stop_annotation_voice_dictation(cx);
            return;
        }
        if self.voice_state.dictating_chat_id.is_some() {
            self.stop_voice_dictation_with_mode(false, cx);
        }
        if self.annotation_voice.active_target_id.is_some() {
            self.cancel_annotation_voice_dictation(cx);
        }
        if !self.ensure_voice_models_ready(cx) {
            return;
        }
        match self
            .runtime
            .start_annotation_voice_dictation(target_id.clone())
        {
            Ok(()) => {
                self.annotation_voice.active_target_id = Some(target_id);
                self.annotation_voice.interim_text.clear();
                self.annotation_voice.started_at = Some(Instant::now());
                self.annotation_voice.last_partial = None;
                self.annotation_voice.flush_on_stop = true;
                cx.notify();
            }
            Err(err) => {
                self.push_toast(err, true);
                cx.notify();
            }
        }
    }

    /// Ends active annotation dictation and flushes any remaining spoken audio into the annotation
    /// transcript sink.
    pub fn stop_annotation_voice_dictation(&mut self, cx: &mut Context<Self>) {
        self.annotation_voice.flush_on_stop = true;
        self.annotation_voice.active_target_id = None;
        self.annotation_voice.started_at = None;
        self.runtime.stop_voice_dictation(true);
        cx.notify();
    }

    /// Cancels active annotation dictation and discards unfinalized interim text without touching
    /// Composer drafts.
    pub fn cancel_annotation_voice_dictation(&mut self, cx: &mut Context<Self>) {
        self.annotation_voice.flush_on_stop = false;
        self.annotation_voice.active_target_id = None;
        self.annotation_voice.started_at = None;
        self.annotation_voice.interim_text.clear();
        self.annotation_voice.last_partial = None;
        self.annotation_voice.pending_insert = None;
        self.runtime.stop_voice_dictation(false);
        cx.notify();
    }

    /// Drains any finalized annotation dictation text queued for `target_id`.
    pub fn take_annotation_voice_insert(&mut self, target_id: &str) -> Option<String> {
        let matches = self
            .annotation_voice
            .pending_insert
            .as_ref()
            .is_some_and(|(tid, _)| tid == target_id);
        matches
            .then(|| {
                self.annotation_voice
                    .pending_insert
                    .take()
                    .map(|(_, text)| text)
            })
            .flatten()
    }

    fn ensure_voice_models_ready(&mut self, cx: &mut Context<Self>) -> bool {
        if self.runtime.voice_is_ready() {
            return true;
        }
        self.push_toast(MISSING_VOICE_MODELS_TOAST, false);
        self.open_settings_section(SettingsSection::Voice, cx);
        false
    }

    pub(super) fn record_voice_dictation_event(
        &mut self,
        target_chat_id: String,
        text: String,
        is_final: bool,
    ) {
        match VoiceTarget::from_wire_key(&target_chat_id) {
            VoiceTarget::Composer { chat_key } => {
                if is_final {
                    self.voice_state.partial_text.clear();
                    self.voice_last_partial = None;
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        self.queue_voice_insert(chat_key, trimmed.to_owned());
                    }
                } else {
                    self.voice_state.partial_text = text.clone();
                    if !text.trim().is_empty() {
                        self.voice_last_partial = Some((chat_key, text));
                    }
                }
            }
            VoiceTarget::Annotation { target_id } => {
                if is_final {
                    self.annotation_voice.interim_text.clear();
                    self.annotation_voice.last_partial = None;
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        self.queue_annotation_voice_insert(target_id, trimmed.to_owned());
                    }
                } else {
                    self.annotation_voice.interim_text = text.clone();
                    if !text.trim().is_empty() {
                        self.annotation_voice.last_partial = Some((target_id, text));
                    }
                }
            }
        }
    }

    pub(super) fn finish_voice_dictation_session(&mut self, error: Option<String>) {
        if error.is_none() {
            if self.voice_flush_on_stop
                && let Some((cid, partial)) = self.voice_last_partial.take()
                && !partial.trim().is_empty()
            {
                self.queue_voice_insert(cid, partial.trim().to_owned());
            }
            if self.annotation_voice.flush_on_stop
                && let Some((tid, partial)) = self.annotation_voice.last_partial.take()
                && !partial.trim().is_empty()
            {
                self.queue_annotation_voice_insert(tid, partial.trim().to_owned());
            }
        }
        self.voice_state.dictating_chat_id = None;
        self.voice_state.partial_text.clear();
        self.voice_started_at = None;
        self.voice_last_partial = None;
        self.voice_flush_on_stop = true;

        self.annotation_voice.active_target_id = None;
        self.annotation_voice.interim_text.clear();
        self.annotation_voice.started_at = None;
        self.annotation_voice.last_partial = None;
        self.annotation_voice.flush_on_stop = true;

        if let Some(err) = error {
            self.push_toast(format!("Voice dictation error: {err}"), true);
        }
    }

    fn queue_voice_insert(&mut self, target_chat_id: String, text: String) {
        match &mut self.voice_dictation_insert {
            Some((existing_cid, existing_text)) if existing_cid == &target_chat_id => {
                *existing_text = append_voice_transcript(existing_text, &text);
            }
            _ => {
                self.voice_dictation_insert = Some((target_chat_id, text));
            }
        }
    }

    fn queue_annotation_voice_insert(&mut self, target_id: String, text: String) {
        match &mut self.annotation_voice.pending_insert {
            Some((existing_tid, existing_text)) if existing_tid == &target_id => {
                *existing_text = append_voice_transcript(existing_text, &text);
            }
            _ => {
                self.annotation_voice.pending_insert = Some((target_id, text));
            }
        }
    }
}
