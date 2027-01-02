use gpui::Context;

use super::types::{
    PartialChannels, PendingVoiceStop, VoiceTarget, apply_voice_event, flush_partial,
    take_matching_voice,
};
use crate::runtime::BackendEvent;
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub(in crate::state) fn record_voice_dictation_event(&mut self, spoken: BackendEvent) {
        let BackendEvent::VoiceDictationEvent {
            session_id,
            target_chat_id,
            text,
            stable_text,
            unstable_tail,
            is_final,
        } = spoken
        else {
            return;
        };
        match VoiceTarget::from_wire_key(&target_chat_id) {
            VoiceTarget::Composer { chat_key } => {
                if !self.composer_listens_to(&session_id) {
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
            VoiceTarget::Annotation { .. } if !self.annotation_voice.listens_to(&session_id) => {}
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

    fn composer_listens_to(&self, session_id: &str) -> bool {
        self.voice_state.dictating_chat_id.is_some() && self.voice_state.session_id == session_id
    }

    pub(super) fn flush_annotation_partial(&mut self) {
        flush_partial(
            &mut self.annotation_voice.last_partial,
            &mut self.annotation_voice.pending_insert,
        );
    }

    pub(in crate::state) fn finish_voice_dictation_session(
        &mut self,
        session_id: &str,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.composer_listens_to(session_id) {
            self.finish_composer_dictation(error, cx);
        } else if self.annotation_voice.listens_to(session_id) {
            if error.is_none() {
                self.flush_annotation_partial();
            }
            self.reset_annotation_voice_state(false);
            if let Some(err) = error {
                self.push_toast(format!("Voice dictation error: {err}"), true);
            }
        }
    }

    pub(in crate::state) fn end_dictation_without_model(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.composer_listens_to(session_id) {
            self.voice_pending_stop = None;
            let _ = self.runtime.take_voice_pre_dictation_draft();
            self.reset_composer_voice_state();
        } else if self.annotation_voice.listens_to(session_id) {
            self.reset_annotation_voice_state(false);
        } else {
            return;
        }
        self.show_missing_voice_models(cx);
    }

    pub(super) fn finish_composer_dictation(
        &mut self,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let pending_stop = self.voice_pending_stop.take();
        if error.is_none() {
            flush_partial(
                &mut self.voice_last_partial,
                &mut self.voice_dictation_insert,
            );
        }
        let _ = self.runtime.take_voice_pre_dictation_draft();
        self.reset_composer_voice_state();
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
            if let Err(err) = self.dispatch_box_with_voice(&chat_key, &queued, plan_mode, cx) {
                self.push_toast(err.public_message(), false);
            }
        }
    }
}
