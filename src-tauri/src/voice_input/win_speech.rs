//! Windows dictation: continuous `SpeechRecognizer` sessions.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use windows::{
    Foundation::TypedEventHandler,
    Media::SpeechRecognition::{
        ISpeechRecognitionConstraint, SpeechContinuousRecognitionCompletedEventArgs,
        SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession,
        SpeechRecognitionHypothesisGeneratedEventArgs, SpeechRecognitionResultStatus,
        SpeechRecognitionScenario, SpeechRecognitionTopicConstraint, SpeechRecognizer,
    },
    core::{HSTRING, Interface},
};

use super::{Signal, Sink};

pub(super) const STOP_ERROR: &str = "Windows dictation could not stop.";

pub(super) struct Active {
    recognizer: SpeechRecognizer,
    session: Option<SpeechContinuousRecognitionSession>,
    hypothesis_token: Option<i64>,
    result_token: Option<i64>,
    completed_token: Option<i64>,
    closed: Arc<AtomicBool>,
}

impl Active {
    fn new(recognizer: SpeechRecognizer) -> Self {
        Self {
            recognizer,
            session: None,
            hypothesis_token: None,
            result_token: None,
            completed_token: None,
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn detach_handlers(&mut self) {
        self.closed.store(true, Ordering::Release);
        if let Some(token) = self.hypothesis_token.take() {
            let _ = self.recognizer.RemoveHypothesisGenerated(token);
        }
        if let Some(session) = self.session.as_ref() {
            if let Some(token) = self.result_token.take() {
                let _ = session.RemoveResultGenerated(token);
            }
            if let Some(token) = self.completed_token.take() {
                let _ = session.RemoveCompleted(token);
            }
        }
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.detach_handlers();
        let _ = self.recognizer.Close();
    }
}

/// Windows asks for microphone access itself when the session starts.
pub(super) fn authorize() -> Result<(), String> {
    Ok(())
}

pub(super) fn open(sink: Sink) -> Result<Active, String> {
    let mut active = Active::new(SpeechRecognizer::new().map_err(speech_error)?);
    let constraint = SpeechRecognitionTopicConstraint::Create(
        SpeechRecognitionScenario::Dictation,
        &HSTRING::from("Sage composer dictation"),
    )
    .map_err(speech_error)?;
    active
        .recognizer
        .Constraints()
        .and_then(|constraints| {
            constraints.Append(&constraint.cast::<ISpeechRecognitionConstraint>()?)
        })
        .map_err(speech_error)?;
    let compiled = active
        .recognizer
        .CompileConstraintsAsync()
        .and_then(|operation| operation.get())
        .map_err(speech_error)?;
    if compiled.Status().map_err(speech_error)? != SpeechRecognitionResultStatus::Success {
        return Err("Windows dictation is unavailable. Check speech language and Online speech recognition settings.".into());
    }
    let session = active
        .recognizer
        .ContinuousRecognitionSession()
        .map_err(speech_error)?;
    active.session = Some(session.clone());
    let hypothesis_sink = sink.clone();
    let hypothesis_closed = active.closed.clone();
    active.hypothesis_token = Some(
        active
            .recognizer
            .HypothesisGenerated(&TypedEventHandler::<
                SpeechRecognizer,
                SpeechRecognitionHypothesisGeneratedEventArgs,
            >::new(move |_, args| {
                if !hypothesis_closed.load(Ordering::Acquire)
                    && let Some(args) = args.as_ref()
                    && let Ok(text) = args.Hypothesis().and_then(|hypothesis| hypothesis.Text())
                {
                    hypothesis_sink(Signal::Partial(text.to_string()));
                }
                Ok(())
            }))
            .map_err(speech_error)?,
    );
    let result_sink = sink.clone();
    let result_closed = active.closed.clone();
    active.result_token = Some(
        session
            .ResultGenerated(&TypedEventHandler::<
                SpeechContinuousRecognitionSession,
                SpeechContinuousRecognitionResultGeneratedEventArgs,
            >::new(move |_, args| {
                if !result_closed.load(Ordering::Acquire)
                    && let Some(args) = args.as_ref()
                    && let Ok(result) = args.Result()
                    && result
                        .Status()
                        .is_ok_and(|status| status == SpeechRecognitionResultStatus::Success)
                    && let Ok(text) = result.Text()
                {
                    result_sink(Signal::Final(text.to_string()));
                }
                Ok(())
            }))
            .map_err(speech_error)?,
    );
    let completed_closed = active.closed.clone();
    active.completed_token = Some(
        session
            .Completed(&TypedEventHandler::<
                SpeechContinuousRecognitionSession,
                SpeechContinuousRecognitionCompletedEventArgs,
            >::new(move |_, args| {
                if completed_closed.swap(true, Ordering::AcqRel) {
                    return Ok(());
                }
                if let Some(args) = args.as_ref()
                    && let Ok(status) = args.Status()
                    && let Some(message) = completed_status_error(status)
                {
                    sink(Signal::Error(message.into()));
                }
                sink(Signal::Completed);
                Ok(())
            }))
            .map_err(speech_error)?,
    );
    session
        .StartAsync()
        .and_then(|operation| operation.get())
        .map_err(speech_error)?;
    Ok(active)
}

pub(super) fn close(mut active: Active, cancel: bool) -> Result<(), ()> {
    active.detach_handlers();
    let session = active.session.as_ref().expect("active voice has a session");
    if cancel {
        session.CancelAsync()
    } else {
        session.StopAsync()
    }
    .and_then(|operation| operation.get())
    .map_err(|_| ())
}

const SPERR_SPEECH_PRIVACY_POLICY_NOT_ACCEPTED: u32 = 0x8004_5509;
const SPERR_AUDIO_NOT_FOUND: u32 = 0x8004_5508;
const SPERR_NO_AUDIO_DEVICE: u32 = 0x8004_550A;
const SPERR_NETWORK_FAILURE: u32 = 0x8004_5504;
const E_ACCESSDENIED: u32 = 0x8007_0005;

fn speech_error(error: windows::core::Error) -> String {
    error_for_hresult(error.code().0 as u32).into()
}

fn error_for_hresult(code: u32) -> &'static str {
    match code {
        SPERR_SPEECH_PRIVACY_POLICY_NOT_ACCEPTED => {
            "Turn on Online speech recognition in Windows Settings (Privacy & security > Speech), then try dictation again."
        }
        E_ACCESSDENIED => {
            "Allow microphone access in Windows Settings (Privacy & security > Microphone), then try dictation again."
        }
        SPERR_AUDIO_NOT_FOUND | SPERR_NO_AUDIO_DEVICE => {
            "No microphone was detected. Connect a microphone and try dictation again."
        }
        SPERR_NETWORK_FAILURE => {
            "Windows dictation could not reach the online speech service. Check your internet connection."
        }
        _ => permission_error(),
    }
}

fn completed_status_error(status: SpeechRecognitionResultStatus) -> Option<&'static str> {
    match status {
        SpeechRecognitionResultStatus::Success
        | SpeechRecognitionResultStatus::UserCanceled
        | SpeechRecognitionResultStatus::TimeoutExceeded
        | SpeechRecognitionResultStatus::PauseLimitExceeded => None,
        SpeechRecognitionResultStatus::NetworkFailure => Some(
            "Windows dictation could not reach the online speech service. Check your internet connection.",
        ),
        SpeechRecognitionResultStatus::MicrophoneUnavailable => {
            Some("No microphone was detected. Connect a microphone and try dictation again.")
        }
        _ => Some(permission_error()),
    }
}

fn permission_error() -> &'static str {
    "Windows dictation failed. Check microphone access and Online speech recognition settings."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_speech_privacy_and_microphone_hresults() {
        assert!(
            error_for_hresult(SPERR_SPEECH_PRIVACY_POLICY_NOT_ACCEPTED)
                .contains("Online speech recognition")
        );
        assert!(error_for_hresult(E_ACCESSDENIED).contains("microphone access"));
        assert!(error_for_hresult(SPERR_AUDIO_NOT_FOUND).contains("No microphone"));
        assert_eq!(error_for_hresult(0x8000_4005), permission_error());
    }

    #[test]
    fn treats_silence_timeouts_as_normal_completion() {
        assert_eq!(
            completed_status_error(SpeechRecognitionResultStatus::Success),
            None
        );
        assert_eq!(
            completed_status_error(SpeechRecognitionResultStatus::UserCanceled),
            None
        );
        assert_eq!(
            completed_status_error(SpeechRecognitionResultStatus::TimeoutExceeded),
            None
        );
        assert_eq!(
            completed_status_error(SpeechRecognitionResultStatus::PauseLimitExceeded),
            None
        );
        assert!(
            completed_status_error(SpeechRecognitionResultStatus::MicrophoneUnavailable)
                .unwrap()
                .contains("No microphone")
        );
    }
}
