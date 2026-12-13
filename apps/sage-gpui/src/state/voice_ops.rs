//! Reactive voice dictation lifecycle, typed `VoiceTarget` routing (`Composer` vs `Annotation`),
//! transcript concatenation, and `Stop & Keep` / `Stop & Send` / `Cancel` ops over `sage-voice`.

use std::time::Instant;

use gpui::Context;

use super::{DRAFT_CHAT_KEY, PendingSendSnapshot, SettingsSection, WorkbenchState};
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
        BackendRuntime::decode_annotation_voice_wire_key(raw).map_or_else(
            || Self::Composer {
                chat_key: raw.to_owned(),
            },
            |id| Self::Annotation {
                target_id: id.to_owned(),
            },
        )
    }
}

/// Live voice dictation telemetry snapshot rendered inside the Composer waveform bar.
#[derive(Debug, Clone, Default)]
pub struct VoiceLiveMetrics {
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub waveform_samples: Vec<f32>,
    pub elapsed_secs: u64,
}

/// Live dictation snapshot for the Annotation Composer (scrolling waveform, interim text,
/// and queued final transcript isolated strictly from Composer drafts).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnnotationVoiceSnapshot {
    pub active: bool,
    pub target_id: Option<String>,
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub waveform_samples: Vec<f32>,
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

fn take_matching_voice(slot: &mut Option<(String, String)>, key: &str) -> Option<String> {
    slot.as_ref()
        .is_some_and(|(k, _)| k == key)
        .then(|| slot.take().map(|(_, t)| t))
        .flatten()
}

fn flush_partial(
    flush: bool,
    partial: &mut Option<(String, String)>,
    queue: &mut Option<(String, String)>,
) {
    if flush
        && let Some((k, p)) = partial.take()
        && !p.trim().is_empty()
    {
        push_queued_voice(queue, k, p.trim().to_owned());
    }
}

fn push_queued_voice(slot: &mut Option<(String, String)>, key: String, text: String) {
    match slot {
        Some((k, existing)) if k == &key => *existing = append_voice_transcript(existing, &text),
        _ => *slot = Some((key, text)),
    }
}

fn apply_voice_event(
    partial: &mut String,
    last_partial: &mut Option<(String, String)>,
    queue: &mut Option<(String, String)>,
    key: String,
    text: String,
    is_final: bool,
) {
    if is_final {
        partial.clear();
        *last_partial = None;
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            push_queued_voice(queue, key, trimmed.to_owned());
        }
    } else {
        *partial = text.clone();
        if !text.trim().is_empty() {
            *last_partial = Some((key, text));
        }
    }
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

    /// Returns live voice capture telemetry including rolling 96-sample waveform history.
    pub fn voice_live_metrics(&self) -> VoiceLiveMetrics {
        let snap = self.runtime.voice_live_snapshot();
        let elapsed_secs = self
            .voice_started_at
            .or(snap.started_at)
            .map_or(0, |t| t.elapsed().as_secs());
        VoiceLiveMetrics {
            model_loaded: snap.model_loaded,
            rms: snap.rms,
            speaking: snap.speaking,
            waveform_samples: snap.waveform_samples,
            elapsed_secs,
        }
    }

    /// Returns live voice capture telemetry and interim/final transcript state for an Annotation
    /// target. Strictly returns `active = false` while Composer dictation is running.
    pub fn annotation_voice_snapshot(&self, target_id: Option<&str>) -> AnnotationVoiceSnapshot {
        let av = &self.annotation_voice;
        let active = av
            .active_target_id
            .as_deref()
            .is_some_and(|a| target_id.is_none_or(|r| a == r));
        let pending_insert = av
            .pending_insert
            .as_ref()
            .and_then(|(tid, t)| target_id.is_none_or(|r| r == tid).then(|| t.clone()));
        if !active {
            return AnnotationVoiceSnapshot {
                target_id: target_id.map(str::to_owned),
                pending_insert,
                ..Default::default()
            };
        }
        let snap = self.runtime.voice_live_snapshot();
        AnnotationVoiceSnapshot {
            active: true,
            target_id: av.active_target_id.clone(),
            model_loaded: snap.model_loaded,
            rms: snap.rms,
            speaking: snap.speaking,
            waveform_samples: snap.waveform_samples,
            elapsed_secs: av
                .started_at
                .or(snap.started_at)
                .map_or(0, |t| t.elapsed().as_secs()),
            interim_text: av.interim_text.clone(),
            pending_insert,
        }
    }

    /// Snapshots the pre-dictation draft for `chat_key` so `Cancel` can restore it cleanly.
    pub fn capture_voice_pre_dictation_draft(&self, chat_key: &str, draft: String) {
        self.runtime
            .set_voice_pre_dictation_draft(Some((chat_key.to_owned(), draft)));
    }

    pub(crate) fn has_voice_pre_dictation_draft(&self, chat_key: &str) -> bool {
        self.runtime.has_voice_pre_dictation_draft(chat_key)
    }

    /// Starts live offline voice dictation for Composer `chat_key`, stops & keeps if already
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
                let pre = self.composer_drafts.get(&chat_key).cloned();
                self.capture_voice_pre_dictation_draft(&chat_key, pre.unwrap_or_default());
                self.reset_composer_voice_state(true);
                self.voice_state.dictating_chat_id = Some(chat_key);
                self.voice_started_at = Some(Instant::now());
            }
            Err(err) => self.push_toast(err, true),
        }
        cx.notify();
    }

    fn reset_composer_voice_state(&mut self, flush_on_stop: bool) {
        self.voice_flush_on_stop = flush_on_stop;
        self.voice_state.dictating_chat_id = None;
        self.voice_state.partial_text.clear();
        self.voice_started_at = None;
        self.voice_last_partial = None;
    }

    fn reset_annotation_voice_state(&mut self, flush_on_stop: bool) {
        self.annotation_voice.flush_on_stop = flush_on_stop;
        self.annotation_voice.active_target_id = None;
        self.annotation_voice.interim_text.clear();
        self.annotation_voice.started_at = None;
        self.annotation_voice.last_partial = None;
    }

    /// Ends active Composer dictation: `flush = true` (`Stop & Keep`) commits finalized + interim
    /// text into the draft; `flush = false` (`Cancel`) discards speech and restores pre-dictation draft.
    pub fn stop_voice_dictation_with_mode(&mut self, flush: bool, cx: &mut Context<Self>) {
        let pre = self.runtime.take_voice_pre_dictation_draft();
        let flush_worker = if !flush {
            self.voice_dictation_insert = None;
            if let Some((chat_key, draft)) = pre {
                if draft.is_empty() {
                    self.composer_drafts.remove(&chat_key);
                } else {
                    self.composer_drafts.insert(chat_key, draft);
                }
            }
            false
        } else {
            let active = self.voice_state.dictating_chat_id.clone();
            let trailing = self.voice_last_partial.take().or_else(|| {
                let p = self.voice_state.partial_text.trim();
                (!p.is_empty()).then(|| (active.unwrap_or_default(), p.to_owned()))
            });
            !trailing.is_some_and(|(cid, text)| {
                let ok = !cid.is_empty() && !text.trim().is_empty();
                if ok {
                    push_queued_voice(&mut self.voice_dictation_insert, cid, text.trim().into());
                }
                ok
            })
        };
        self.reset_composer_voice_state(flush_worker);
        self.runtime.stop_voice_dictation(flush_worker);
        cx.notify();
    }

    /// Stops Composer dictation and drains queued finalized + interim text for immediate send.
    pub fn take_voice_text_for_send(&mut self, chat_key: &str, cx: &mut Context<Self>) -> String {
        let _ = self.runtime.take_voice_pre_dictation_draft();
        let queued =
            take_matching_voice(&mut self.voice_dictation_insert, chat_key).unwrap_or_default();
        let partial = take_matching_voice(&mut self.voice_last_partial, chat_key)
            .unwrap_or_else(|| self.voice_state.partial_text.clone());
        self.reset_composer_voice_state(false);
        self.runtime.stop_voice_dictation(false);
        cx.notify();
        append_voice_transcript(&queued, &partial)
    }

    /// Stops dictation, commits all finalized + interim text, and immediately sends the prompt.
    pub fn stop_voice_dictation_and_send(
        &mut self,
        chat_key: &str,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let trailing = self.take_voice_text_for_send(chat_key, cx);
        let base = self
            .composer_drafts
            .get(chat_key)
            .map_or("", String::as_str);
        let prompt = append_voice_transcript(base, &trailing);
        if prompt.trim().is_empty() {
            return Err("Prompt is empty.".into());
        }
        let cid = (chat_key != DRAFT_CHAT_KEY).then(|| chat_key.to_owned());
        let snap = PendingSendSnapshot {
            raw_draft: prompt.clone(),
            attachments: self.attachments_for(chat_key).to_vec(),
            chips: self.context_chips_for(chat_key).to_vec(),
        };
        let res = self.dispatch_prompt_with_snapshot(
            cid,
            prompt.clone(),
            plan_mode,
            vec![],
            Some(snap),
            cx,
        );
        if res.is_ok() {
            self.clear_composer_extras(chat_key, cx);
        } else {
            self.composer_drafts.insert(chat_key.to_owned(), prompt);
        }
        res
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
                self.reset_annotation_voice_state(true);
                self.annotation_voice.active_target_id = Some(target_id);
                self.annotation_voice.started_at = Some(Instant::now());
            }
            Err(err) => self.push_toast(err, true),
        }
        cx.notify();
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
        self.annotation_voice.pending_insert = None;
        self.reset_annotation_voice_state(false);
        self.runtime.stop_voice_dictation(false);
        cx.notify();
    }

    /// Drains any finalized annotation dictation text queued for `target_id`.
    pub fn take_annotation_voice_insert(&mut self, target_id: &str) -> Option<String> {
        take_matching_voice(&mut self.annotation_voice.pending_insert, target_id)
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
                if self.voice_state.dictating_chat_id.is_none() && !self.voice_flush_on_stop {
                    return;
                }
                apply_voice_event(
                    &mut self.voice_state.partial_text,
                    &mut self.voice_last_partial,
                    &mut self.voice_dictation_insert,
                    chat_key,
                    text,
                    is_final,
                );
            }
            VoiceTarget::Annotation { target_id } => apply_voice_event(
                &mut self.annotation_voice.interim_text,
                &mut self.annotation_voice.last_partial,
                &mut self.annotation_voice.pending_insert,
                target_id,
                text,
                is_final,
            ),
        }
    }

    pub(super) fn finish_voice_dictation_session(&mut self, error: Option<String>) {
        if error.is_none() {
            flush_partial(
                self.voice_flush_on_stop,
                &mut self.voice_last_partial,
                &mut self.voice_dictation_insert,
            );
            flush_partial(
                self.annotation_voice.flush_on_stop,
                &mut self.annotation_voice.last_partial,
                &mut self.annotation_voice.pending_insert,
            );
        }
        let _ = self.runtime.take_voice_pre_dictation_draft();
        self.reset_composer_voice_state(true);
        self.reset_annotation_voice_state(true);
        if let Some(err) = error {
            self.push_toast(format!("Voice dictation error: {err}"), true);
        }
    }
}
