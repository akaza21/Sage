//! Reactive voice dictation lifecycle, typed `VoiceTarget` routing (`Composer` vs `Annotation`),
//! word-by-word LocalAgreement partial tracking, and lossless `Stop & Keep` / `Stop & Send` /
//! `Cancel` orchestration over `sage-voice`.

#[path = "voice_types.rs"]
mod types;

use std::time::{Duration, Instant};

use gpui::Context;

pub use self::types::{
    AnnotationVoiceSnapshot, AnnotationVoiceState, PendingVoiceStop, VoiceLiveMetrics, VoiceTarget,
    append_voice_transcript,
};
use self::types::{PartialChannels, apply_voice_event, flush_partial, take_matching_voice};
use super::{
    DRAFT_CHAT_KEY, NEW_THREAD_KEY, PendingSendSnapshot, SettingsSection, UnsentPrompt,
    WorkbenchState,
};

const MISSING_VOICE_MODELS_TOAST: &str =
    "Download offline voice models in Settings -> Voice to enable dictation.";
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
                    state.finish_voice_dictation_session(None, cx);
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
            self.reset_composer_voice_state(false);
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
        self.voice_flush_on_stop = true;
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
        self.voice_flush_on_stop = true;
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
        self.dispatch_voice_prompt(chat_key, &trailing, plan_mode, cx)
    }

    fn dispatch_voice_prompt(
        &mut self,
        chat_key: &str,
        trailing: &str,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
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
            return Err("Prompt is empty.".into());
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
        stable_text: String,
        unstable_tail: String,
        is_final: bool,
    ) {
        match VoiceTarget::from_wire_key(&target_chat_id) {
            VoiceTarget::Composer { chat_key } => {
                if self.voice_state.dictating_chat_id.is_none() && !self.voice_flush_on_stop {
                    return;
                }
                apply_voice_event(
                    PartialChannels {
                        full: &mut self.voice_state.partial_text,
                        stable: &mut self.voice_state.stable_partial_text,
                        unstable: &mut self.voice_state.unstable_tail_text,
                        last_partial: &mut self.voice_last_partial,
                        queue: &mut self.voice_dictation_insert,
                    },
                    chat_key,
                    text,
                    stable_text,
                    unstable_tail,
                    is_final,
                );
            }
            VoiceTarget::Annotation { target_id } => apply_voice_event(
                PartialChannels {
                    full: &mut self.annotation_voice.interim_text,
                    stable: &mut self.annotation_voice.stable_interim_text,
                    unstable: &mut self.annotation_voice.unstable_tail_text,
                    last_partial: &mut self.annotation_voice.last_partial,
                    queue: &mut self.annotation_voice.pending_insert,
                },
                target_id,
                text,
                stable_text,
                unstable_tail,
                is_final,
            ),
        }
    }

    pub(super) fn finish_voice_dictation_session(
        &mut self,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let pending_stop = self.voice_pending_stop.take();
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
            return;
        }
        if let Some(PendingVoiceStop::Send {
            chat_key,
            plan_mode,
        }) = pending_stop
        {
            let queued = take_matching_voice(&mut self.voice_dictation_insert, &chat_key)
                .unwrap_or_default();
            if let Err(err) = self.dispatch_voice_prompt(&chat_key, &queued, plan_mode, cx) {
                self.push_toast(err, false);
            }
        }
    }
}
