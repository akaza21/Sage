use std::process::ChildStdout;

use sage_voice::{WorkerEvent, read_frame};

use super::{BackendEvent, LiveVoiceTelemetry, RuntimeEvent, VoiceManager, lock_or_recover};

impl VoiceManager {
    pub(super) fn forward_worker_events(
        &self,
        stdout: &mut ChildStdout,
        session_id: &str,
        wire_key: &str,
    ) -> (Option<String>, bool) {
        let (mut last_error, mut ended) = (None, false);
        while let Ok(Some(event)) = read_frame::<WorkerEvent>(stdout) {
            let (text, stable_text, unstable_tail, is_final) = match event {
                WorkerEvent::Loaded { .. } => {
                    self.update_telemetry(session_id, |t| t.model_loaded = true);
                    continue;
                }
                WorkerEvent::AudioLevel { rms } => {
                    self.update_telemetry(session_id, |t| t.push_audio_level(rms));
                    continue;
                }
                WorkerEvent::Error { message, .. } => {
                    last_error = Some(message);
                    continue;
                }
                WorkerEvent::SessionEnded { .. } => {
                    ended = true;
                    break;
                }
                WorkerEvent::Partial {
                    text,
                    stable_text,
                    unstable_tail,
                    ..
                } => (text, stable_text, unstable_tail, false),
                WorkerEvent::Final { text, .. } => (text, String::new(), String::new(), true),
            };
            self.update_telemetry(session_id, |t| t.model_loaded = true);
            let _ = self
                .events
                .send(RuntimeEvent::Local(BackendEvent::VoiceDictationEvent {
                    session_id: session_id.to_owned(),
                    target_chat_id: wire_key.to_owned(),
                    text,
                    stable_text,
                    unstable_tail,
                    is_final,
                }));
        }
        self.update_telemetry(session_id, |t| *t = LiveVoiceTelemetry::default());
        (last_error, ended)
    }

    fn update_telemetry(&self, session_id: &str, update: impl FnOnce(&mut LiveVoiceTelemetry)) {
        let mut telemetry = lock_or_recover(&self.telemetry);
        if telemetry.session_id.as_deref() == Some(session_id) {
            update(&mut telemetry);
        }
    }
}
