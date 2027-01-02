//! Reactive voice dictation lifecycle, typed `VoiceTarget` routing (`Composer` vs `Annotation`),
//! word-by-word LocalAgreement partial tracking, and lossless `Stop & Keep` / `Stop & Send` /
//! `Cancel` orchestration over `sage-voice`.

#[path = "voice_events.rs"]
mod events;
#[path = "voice_types.rs"]
mod types;

use std::time::{Duration, Instant};

use gpui::Context;

use self::types::take_matching_voice;
pub use self::types::{
    AnnotationVoiceSnapshot, AnnotationVoiceState, PendingVoiceStop, VoiceLiveMetrics, VoiceTarget,
    append_voice_transcript,
};
use super::{
    DRAFT_CHAT_KEY, NEW_THREAD_KEY, PendingSendSnapshot, SettingsSection, UnsentPrompt,
    WorkbenchState,
};

const MISSING_VOICE_MODELS_TOAST: &str =
    "Download offline voice models in Settings, Voice to enable dictation.";
const STOP_FLUSH_TIMEOUT: Duration = Duration::from_millis(1500);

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
        let elapsed = self
            .voice_started_at
            .or(snap.started_at)
            .map_or(Duration::ZERO, |t| t.elapsed());
        VoiceLiveMetrics {
            model_loaded: snap.model_loaded,
            rms: snap.rms,
            speaking: snap.speaking,
            stopping: self.voice_state.stopping,
            waveform_samples: snap.waveform_samples,
            elapsed_secs: elapsed.as_secs(),
            elapsed_ms: elapsed.as_millis() as u64,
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
        let elapsed = av
            .started_at
            .or(snap.started_at)
            .map_or(Duration::ZERO, |t| t.elapsed());
        AnnotationVoiceSnapshot {
            active: true,
            target_id: av.active_target_id.clone(),
            model_loaded: snap.model_loaded,
            rms: snap.rms,
            speaking: snap.speaking,
            waveform_samples: snap.waveform_samples,
            elapsed_secs: elapsed.as_secs(),
            elapsed_ms: elapsed.as_millis() as u64,
            interim_text: av.interim_text.clone(),
            stable_interim_text: av.stable_interim_text.clone(),
            unstable_tail_text: av.unstable_tail_text.clone(),
            pending_insert,
        }
    }

    /// Snapshots the pre-dictation draft for `chat_key` so `Cancel` can restore it cleanly.
    pub fn capture_voice_pre_dictation_draft(&self, chat_key: &str, draft: String) {
        self.runtime
            .set_voice_pre_dictation_draft(Some((chat_key.to_owned(), draft)));
    }

    pub fn has_voice_pre_dictation_draft(&self, chat_key: &str) -> bool {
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
            Ok(session_id) => {
                self.keep_words_for_another_chat(&chat_key);
                let pre = self.composer_drafts.get(&chat_key).cloned();
                self.capture_voice_pre_dictation_draft(&chat_key, pre.unwrap_or_default());
                self.reset_composer_voice_state();
                self.voice_state.dictating_chat_id = Some(chat_key);
                self.voice_state.session_id = session_id;
                self.voice_started_at = Some(Instant::now());
            }
            Err(err) => self.push_toast(err.public_message(), true),
        }
        cx.notify();
    }

    fn keep_words_for_another_chat(&mut self, chat_key: &str) {
        if let Some((other, words)) = self
            .voice_dictation_insert
            .take_if(|(queued_for, _)| queued_for != chat_key)
        {
            let draft = self.composer_drafts.entry(other).or_default();
            *draft = append_voice_transcript(draft, &words);
        }
    }

    /// Stops whatever is being dictated and keeps the words, from anywhere in the app.
    pub fn stop_dictation_keeping_words(&mut self, cx: &mut Context<Self>) {
        if self.annotation_voice.active_target_id.is_some() {
            self.stop_annotation_voice_dictation(cx);
        } else {
            self.stop_voice_dictation_with_mode(true, cx);
        }
    }

    pub fn is_recording(&self) -> bool {
        self.active_voice_target().is_some() && !self.voice_state.stopping
    }

    pub(crate) fn cancel_dictation_for_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        match self.active_voice_target() {
            Some(VoiceTarget::Composer { chat_key }) if chat_key == chat_id => {
                self.stop_voice_dictation_with_mode(false, cx);
            }
            Some(VoiceTarget::Annotation { target_id }) if target_id.contains(chat_id) => {
                self.cancel_annotation_voice_dictation(cx);
            }
            _ => {}
        }
    }

    fn reset_composer_voice_state(&mut self) {
        self.voice_state.dictating_chat_id = None;
        self.voice_state.partial_text.clear();
        self.voice_state.stable_partial_text.clear();
        self.voice_state.unstable_tail_text.clear();
        self.voice_state.stopping = false;
        self.voice_started_at = None;
        self.voice_last_partial = None;
        self.voice_pending_stop = None;
        self.voice_stop_timeout_task = None;
    }

    fn reset_annotation_voice_state(&mut self, flush_on_stop: bool) {
        self.annotation_voice.flush_on_stop = flush_on_stop;
        self.annotation_voice.active_target_id = None;
        self.annotation_voice.interim_text.clear();
        self.annotation_voice.stable_interim_text.clear();
        self.annotation_voice.unstable_tail_text.clear();
        self.annotation_voice.started_at = None;
        self.annotation_voice.last_partial = None;
    }

    fn arm_voice_stop_timeout(&mut self, cx: &mut Context<Self>) {
        self.voice_stop_timeout_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STOP_FLUSH_TIMEOUT).await;
            let _ = this.update(cx, |state, cx| {
                if state.voice_state.stopping || state.voice_pending_stop.is_some() {
                    state.finish_composer_dictation(None, cx);
                    cx.notify();
                }
            });
        }));
    }

    /// Ends active Composer dictation:
    /// - `flush = true` (`Stop & Keep`): asks the worker to drain & decode trailing audio into
    ///   `WorkerEvent::Final` (bounded by `1.5 s` timeout) before closing and committing text.
    /// - `flush = false` (`Cancel`): discards speech immediately and restores pre-dictation draft.
    pub fn stop_voice_dictation_with_mode(&mut self, flush: bool, cx: &mut Context<Self>) {
        if !flush {
            let pre = self.runtime.take_voice_pre_dictation_draft();
            self.voice_dictation_insert = None;
            if let Some((chat_key, draft)) = pre {
                if draft.is_empty() {
                    self.composer_drafts.remove(&chat_key);
                } else {
                    self.composer_drafts.insert(chat_key, draft);
                }
            }
            self.reset_composer_voice_state();
            self.runtime.stop_voice_dictation(false);
            cx.notify();
            return;
        }
        let Some(chat_key) = self.voice_state.dictating_chat_id.clone() else {
            return;
        };
        if self.voice_state.stopping {
            return;
        }
        let had_worker = self.runtime.has_active_voice_worker();
        self.voice_state.stopping = true;
        self.voice_pending_stop = Some(PendingVoiceStop::Keep { chat_key });
        self.runtime.stop_voice_dictation(true);
        if had_worker {
            self.arm_voice_stop_timeout(cx);
        }
        cx.notify();
    }

    /// Requests a lossless worker flush on `Stop & Send` (`↑`): waits boundedly (up to `1.5 s`)
    /// for the worker's final `WorkerEvent::Final` + `SessionEnded` before dispatching the prompt.
    pub fn begin_voice_stop_and_send(
        &mut self,
        chat_key: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) {
        if self.voice_state.stopping {
            return;
        }
        let had_worker = self.runtime.has_active_voice_worker();
        self.voice_state.stopping = true;
        self.voice_pending_stop = Some(PendingVoiceStop::Send {
            chat_key,
            plan_mode,
        });
        self.runtime.stop_voice_dictation(true);
        if had_worker {
            self.arm_voice_stop_timeout(cx);
        }
        cx.notify();
    }

    /// Stops Composer dictation and drains queued finalized + interim text for immediate send
    /// when no live worker flush is pending.
    pub fn take_voice_text_for_send(&mut self, chat_key: &str, cx: &mut Context<Self>) -> String {
        let _ = self.runtime.take_voice_pre_dictation_draft();
        let queued =
            take_matching_voice(&mut self.voice_dictation_insert, chat_key).unwrap_or_default();
        let partial = take_matching_voice(&mut self.voice_last_partial, chat_key)
            .unwrap_or_else(|| self.voice_state.partial_text.clone());
        self.reset_composer_voice_state();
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
    ) -> sage_core::error::AppResult<String> {
        let trailing = self.take_voice_text_for_send(chat_key, cx);
        self.dispatch_box_with_voice(chat_key, &trailing, plan_mode, cx)
    }

    pub(super) fn dispatch_box_with_voice(
        &mut self,
        chat_key: &str,
        trailing: &str,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> sage_core::error::AppResult<String> {
        let base = self
            .composer_drafts
            .get(chat_key)
            .map_or("", String::as_str);
        let raw_prompt = append_voice_transcript(base, trailing);
        let attachments = self.attachments_for(chat_key).to_vec();
        let chips = self.context_chips_for(chat_key).to_vec();
        let mut images: Vec<_> = attachments
            .iter()
            .filter_map(|a| Some((a.image_media_type?, a.image_bytes.as_ref()?.clone())))
            .collect();
        for chip in &chips {
            images.extend(chip.images.iter().cloned());
        }
        let composed = super::compose_prompt(raw_prompt.trim(), &attachments, &chips);
        if composed.trim().is_empty() && images.is_empty() {
            return Err(sage_core::error::AppError::InvalidRequest(
                "Prompt is empty.".into(),
            ));
        }
        let snap = PendingSendSnapshot {
            raw_draft: raw_prompt.clone(),
            attachments,
            chips,
        };
        let res = if chat_key == NEW_THREAD_KEY {
            let unsent = UnsentPrompt {
                prompt: composed,
                plan_mode,
                images,
                snapshot: snap,
            };
            self.start_thread(unsent, false, cx)
        } else {
            let cid = (chat_key != DRAFT_CHAT_KEY).then(|| chat_key.to_owned());
            self.dispatch_prompt_with_snapshot(cid, composed, plan_mode, images, Some(snap), cx)
        };
        if res.is_ok() {
            self.clear_composer_extras(chat_key, cx);
        } else {
            self.composer_drafts.insert(chat_key.to_owned(), raw_prompt);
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
        if self.voice_state.stopping {
            self.finish_composer_dictation(None, cx);
        } else if self.voice_state.dictating_chat_id.is_some() {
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
            Ok(session_id) => {
                self.flush_annotation_partial();
                self.reset_annotation_voice_state(true);
                self.annotation_voice.session_id = session_id;
                self.annotation_voice.active_target_id = Some(target_id);
                self.annotation_voice.started_at = Some(Instant::now());
            }
            Err(err) => self.push_toast(err.public_message(), true),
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
        let may_start = self.runtime.voice_may_start();
        if !may_start {
            self.show_missing_voice_models(cx);
        }
        may_start
    }

    pub(super) fn show_missing_voice_models(&mut self, cx: &mut Context<Self>) {
        self.push_toast(MISSING_VOICE_MODELS_TOAST, false);
        self.open_settings_section(SettingsSection::Voice, cx);
    }
}
