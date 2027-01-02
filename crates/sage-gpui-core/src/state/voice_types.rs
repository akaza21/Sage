//! Typed voice dictation targets, telemetry snapshots, and pure transcript helpers.

use std::time::Instant;

use crate::runtime::BackendRuntime;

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

/// Pending action waiting for the voice worker's bounded lossless `Stop` flush to emit `Final`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingVoiceStop {
    Keep { chat_key: String },
    Send { chat_key: String, plan_mode: bool },
}

/// Live voice dictation telemetry snapshot rendered inside the Composer waveform bar.
#[derive(Debug, Clone, Default)]
pub struct VoiceLiveMetrics {
    pub model_loaded: bool,
    pub rms: f32,
    pub speaking: bool,
    pub stopping: bool,
    pub waveform_samples: Vec<f32>,
    pub elapsed_secs: u64,
    pub elapsed_ms: u64,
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
    pub elapsed_ms: u64,
    pub interim_text: String,
    pub stable_interim_text: String,
    pub unstable_tail_text: String,
    pub pending_insert: Option<String>,
}

/// Isolated annotation-target voice dictation state held on `WorkbenchState`.
#[derive(Debug, Clone, Default)]
pub struct AnnotationVoiceState {
    pub active_target_id: Option<String>,
    pub session_id: String,
    pub interim_text: String,
    pub stable_interim_text: String,
    pub unstable_tail_text: String,
    pub pending_insert: Option<(String, String)>,
    pub started_at: Option<Instant>,
    pub(super) last_partial: Option<(String, String)>,
    pub(super) flush_on_stop: bool,
}

impl AnnotationVoiceState {
    pub(super) fn listens_to(&self, session_id: &str) -> bool {
        (self.active_target_id.is_some() || self.flush_on_stop) && self.session_id == session_id
    }
}

pub(super) fn take_matching_voice(
    slot: &mut Option<(String, String)>,
    key: &str,
) -> Option<String> {
    slot.as_ref()
        .is_some_and(|(k, _)| k == key)
        .then(|| slot.take().map(|(_, t)| t))
        .flatten()
}

pub(super) fn flush_partial(
    partial: &mut Option<(String, String)>,
    queue: &mut Option<(String, String)>,
) {
    if let Some((k, p)) = partial.take()
        && !p.trim().is_empty()
    {
        push_queued_voice(queue, k, p.trim().to_owned());
    }
}

pub(super) fn push_queued_voice(slot: &mut Option<(String, String)>, key: String, text: String) {
    match slot {
        Some((k, existing)) if k == &key => *existing = append_voice_transcript(existing, &text),
        _ => *slot = Some((key, text)),
    }
}

pub(super) struct PartialChannels<'a> {
    pub full: &'a mut String,
    pub stable: &'a mut String,
    pub unstable: &'a mut String,
    pub last_partial: &'a mut Option<(String, String)>,
    pub queue: &'a mut Option<(String, String)>,
}

pub(super) fn apply_voice_event(
    ch: PartialChannels<'_>,
    key: String,
    text: String,
    stable_text: String,
    unstable_tail: String,
    is_final: bool,
) {
    if is_final {
        ch.full.clear();
        ch.stable.clear();
        ch.unstable.clear();
        *ch.last_partial = None;
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            push_queued_voice(ch.queue, key, trimmed.to_owned());
        }
    } else {
        *ch.full = text.clone();
        *ch.stable = stable_text;
        *ch.unstable = unstable_tail;
        if !text.trim().is_empty() {
            *ch.last_partial = Some((key, text));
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
