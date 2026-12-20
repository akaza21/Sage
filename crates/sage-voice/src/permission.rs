//! Cross-platform microphone permission state machine and native macOS AVFoundation bindings.
use serde::{Deserialize, Serialize};

use crate::error::VoiceError;
use MicrophonePermissionStatus as S;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicrophonePermissionStatus {
    #[default]
    Unknown,
    Granted,
    Denied,
    Restricted,
    Prompting,
}

impl MicrophonePermissionStatus {
    pub fn badge_label(self) -> &'static str {
        match self {
            S::Unknown => "Not requested",
            S::Granted => "Allowed",
            S::Denied => "Blocked",
            S::Restricted => "Restricted",
            S::Prompting => "Waiting for approval…",
        }
    }

    pub fn from_macos_auth_status(raw: isize) -> Self {
        match raw {
            1 => S::Restricted,
            2 => S::Denied,
            3 => S::Granted,
            _ => S::Unknown,
        }
    }

    pub fn actionable_message(self) -> Option<&'static str> {
        self.actionable_message_for_os(std::env::consts::OS)
    }

    pub fn actionable_message_for_os(self, os: &str) -> Option<&'static str> {
        const MAC_DENIED: &str = "Microphone access is blocked for Sage. Allow Sage in System Settings -> Privacy & Security -> Microphone, then try again.";
        const WIN_DENIED: &str = "Microphone access is blocked. Allow apps to use the microphone in your system privacy settings (Windows: Settings > Privacy & security > Microphone), then try again.";
        const OTHER_DENIED: &str = "Microphone access is blocked. Allow microphone access in your system privacy settings, then try again.";
        match (self, os) {
            (S::Granted, _) => None,
            (S::Denied, "macos") => Some(MAC_DENIED),
            (S::Denied, "windows") => Some(WIN_DENIED),
            (S::Denied, _) => Some(OTHER_DENIED),
            (S::Restricted, _) => Some(
                "Microphone access is restricted by system policy (such as Screen Time or device management).",
            ),
            (S::Prompting, _) => Some(
                "Allow Sage to access the microphone in the system prompt, then start dictation again.",
            ),
            (S::Unknown, _) => Some(
                "Microphone access has not been granted yet. Allow Sage when prompted, then try again.",
            ),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MicrophonePermissionMachine {
    status: S,
    prompt_in_flight: bool,
}

impl MicrophonePermissionMachine {
    pub fn new(initial: S) -> Self {
        Self {
            status: initial,
            prompt_in_flight: initial == S::Prompting,
        }
    }

    pub fn status(&self) -> S {
        self.status
    }

    pub fn sync_os_status(&mut self, os: S) -> S {
        match os {
            S::Unknown if self.prompt_in_flight => self.status = S::Prompting,
            S::Prompting => (self.prompt_in_flight, self.status) = (true, S::Prompting),
            other => (self.prompt_in_flight, self.status) = (false, other),
        }
        self.status
    }

    pub fn complete_prompt(&mut self, granted: bool) -> S {
        self.prompt_in_flight = false;
        self.status = if granted { S::Granted } else { S::Denied };
        self.status
    }

    pub fn preflight_capture(
        &mut self,
        os: S,
        prompt: impl FnOnce() -> Result<(), VoiceError>,
    ) -> Result<(), VoiceError> {
        match self.sync_os_status(os) {
            S::Granted => Ok(()),
            S::Denied => Err(VoiceError::MicrophonePermissionDenied),
            S::Restricted => Err(VoiceError::MicrophonePermissionRestricted),
            S::Prompting => Err(VoiceError::MicrophonePermissionPrompting),
            S::Unknown => {
                prompt()?;
                (self.prompt_in_flight, self.status) = (true, S::Prompting);
                Err(VoiceError::MicrophonePermissionPrompting)
            }
        }
    }

    /// Replaces any prior handle, enforces permission preflight, and opens a capture handle
    /// only when permission is `Granted`.
    pub fn start_guarded<H>(
        &mut self,
        active: &mut Option<H>,
        os: S,
        prompt: impl FnOnce() -> Result<(), VoiceError>,
        open: impl FnOnce() -> Result<H, VoiceError>,
    ) -> Result<(), VoiceError> {
        *active = None;
        self.preflight_capture(os, prompt)?;
        *active = Some(open()?);
        Ok(())
    }
}

pub fn ensure_microphone_permission_for_capture() -> Result<(), VoiceError> {
    match query_microphone_permission() {
        S::Granted => Ok(()),
        S::Denied => Err(VoiceError::MicrophonePermissionDenied),
        S::Restricted => Err(VoiceError::MicrophonePermissionRestricted),
        S::Unknown | S::Prompting => Err(VoiceError::MicrophonePermissionPrompting),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::MicrophonePermissionStatus as S;
    use crate::error::VoiceError;
    use block2::RcBlock;
    use objc2::runtime::{AnyClass, Bool};
    use objc2_foundation::{NSBundle, NSString};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: &'static NSString;
    }

    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

    pub(super) fn query() -> S {
        let Some(dev) = AnyClass::get(c"AVCaptureDevice") else {
            return S::Unknown;
        };
        // SAFETY: macOS 10.14+ AVCaptureDevice class method with immutable AVFoundation constant.
        let raw: isize =
            unsafe { objc2::msg_send![dev, authorizationStatusForMediaType: AVMediaTypeAudio] };
        match S::from_macos_auth_status(raw) {
            S::Unknown if IN_FLIGHT.load(Ordering::Acquire) => S::Prompting,
            S::Unknown => S::Unknown,
            resolved => {
                IN_FLIGHT.store(false, Ordering::Release);
                resolved
            }
        }
    }

    pub(super) fn request() -> Result<(), VoiceError> {
        let key = NSString::from_str("NSMicrophoneUsageDescription");
        if NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&key)
            .is_none()
        {
            return Err(VoiceError::MissingMicrophoneUsageDescription);
        }
        if IN_FLIGHT.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let Some(dev) = AnyClass::get(c"AVCaptureDevice") else {
            IN_FLIGHT.store(false, Ordering::Release);
            return Err(VoiceError::MicrophonePermissionDenied);
        };
        let done = RcBlock::new(|_: Bool| IN_FLIGHT.store(false, Ordering::Release));
        // SAFETY: documented AVCaptureDevice class method; AVFoundation copies block until completion.
        let _: () = unsafe {
            objc2::msg_send![dev, requestAccessForMediaType: AVMediaTypeAudio, completionHandler: &*done]
        };
        Ok(())
    }
}

pub fn query_microphone_permission() -> S {
    #[cfg(target_os = "macos")]
    {
        mac::query()
    }
    #[cfg(not(target_os = "macos"))]
    {
        S::Granted
    }
}

pub fn request_microphone_permission() -> Result<(), VoiceError> {
    #[cfg(target_os = "macos")]
    {
        mac::request()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(())
    }
}
