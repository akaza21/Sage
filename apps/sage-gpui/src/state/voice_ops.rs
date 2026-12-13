//! Reactive voice dictation lifecycle, transcript concatenation, and `Stop & Insert` / `Cancel` ops.

use std::time::Instant;

use gpui::Context;

use super::{SettingsSection, WorkbenchState};

/// Live voice dictation telemetry snapshot rendered inside the Composer speaking banner.
#[derive(Debug, Clone, Default)]
pub struct VoiceLiveMetrics {
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub level_bars: [f32; 12],
    pub elapsed_secs: u64,
}

/// Joins a dictated utterance cleanly onto an existing composer draft without double spaces.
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
    /// Returns live voice capture telemetry (`model_loaded`, `rms`, `speaking`, 12 waveform bars,
    /// and elapsed recording seconds) for the active dictation session.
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

    /// Starts live offline voice dictation for `chat_key`, stops & inserts if already active,
    /// or deep-links straight to `Settings -> Voice` if the Parakeet models are not ready yet.
    pub fn start_or_toggle_voice_dictation(&mut self, chat_key: String, cx: &mut Context<Self>) {
        if self.voice_state.dictating_chat_id.is_some() {
            self.stop_voice_dictation_with_mode(true, cx);
            return;
        }
        if !self.runtime.voice_is_ready() {
            self.push_toast(
                "Download offline voice models in Settings -> Voice to enable dictation.",
                false,
            );
            self.open_settings_section(SettingsSection::Voice, cx);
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

    /// Ends active dictation: `flush = true` (`Stop & Insert`) flushes final audio into the
    /// composer draft; `flush = false` (`Cancel`) discards any unfinalized partial text.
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

    pub(super) fn record_voice_dictation_event(
        &mut self,
        target_chat_id: String,
        text: String,
        is_final: bool,
    ) {
        if is_final {
            self.voice_state.partial_text.clear();
            self.voice_last_partial = None;
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                self.queue_voice_insert(target_chat_id, trimmed.to_owned());
            }
        } else {
            self.voice_state.partial_text = text.clone();
            if !text.trim().is_empty() {
                self.voice_last_partial = Some((target_chat_id, text));
            }
        }
    }

    pub(super) fn finish_voice_dictation_session(&mut self, error: Option<String>) {
        if error.is_none()
            && self.voice_flush_on_stop
            && let Some((cid, partial)) = self.voice_last_partial.take()
            && !partial.trim().is_empty()
        {
            self.queue_voice_insert(cid, partial.trim().to_owned());
        }
        self.voice_state.dictating_chat_id = None;
        self.voice_state.partial_text.clear();
        self.voice_started_at = None;
        self.voice_last_partial = None;
        self.voice_flush_on_stop = true;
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
}
