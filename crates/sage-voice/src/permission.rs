//! Cross-platform microphone permission status and native macOS AVFoundation bindings.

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
    /// Platform enforces mic privacy at capture open without a pre-query API (Windows/Linux).
    SystemManaged,
}

impl MicrophonePermissionStatus {
    pub fn badge_label(self) -> &'static str {
        match self {
            S::Unknown => "Not requested",
            S::Granted => "Allowed",
            S::Denied => "Blocked",
            S::Restricted => "Restricted",
            S::Prompting => "Waiting for approval…",
            S::SystemManaged => "Managed by OS",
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
        match (self, os) {
            (S::Granted, _) => None,
            (S::SystemManaged, "windows") => {
                Some("Managed by Windows (Settings > Privacy & security > Microphone).")
            }
            (S::SystemManaged, _) => Some("Microphone privacy is managed by your OS."),
            (S::Denied, "macos") => {
                Some("Blocked. Enable Sage in System Settings -> Privacy & Security -> Microphone.")
            }
            (S::Denied, "windows") => {
                Some("Blocked. Allow apps in Settings > Privacy & security > Microphone.")
            }
            (S::Denied, _) => Some("Blocked. Allow microphone access in system privacy settings."),
            (S::Restricted, _) => Some("Microphone access is restricted by system policy."),
            (S::Prompting, _) => {
                Some("Allow Sage in the system microphone prompt, then try again.")
            }
            (S::Unknown, _) => Some("Microphone access has not been granted yet."),
        }
    }
}

/// Evaluates whether capture may start for `status`, invoking `trigger_prompt` once on `Unknown`.
pub fn preflight_microphone_permission(
    status: S,
    trigger_prompt: impl FnOnce() -> Result<(), VoiceError>,
) -> Result<(), VoiceError> {
    match status {
        S::Granted | S::SystemManaged => Ok(()),
        S::Denied => Err(VoiceError::MicrophonePermissionDenied),
        S::Restricted => Err(VoiceError::MicrophonePermissionRestricted),
        S::Prompting => Err(VoiceError::MicrophonePermissionPrompting),
        S::Unknown => {
            trigger_prompt()?;
            Err(VoiceError::MicrophonePermissionPrompting)
        }
    }
}

/// Refuses audio capture startup inside `--voice-worker` unless permission allows capture.
pub fn ensure_microphone_permission_for_capture() -> Result<(), VoiceError> {
    preflight_microphone_permission(query_microphone_permission(), || {
        Err(VoiceError::MicrophonePermissionPrompting)
    })
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use block2::RcBlock;
    use objc2::runtime::{AnyClass, Bool};
    use objc2_foundation::{NSBundle, NSString};

    use super::MicrophonePermissionStatus as S;
    use crate::error::VoiceError;

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: &'static NSString;
    }

    type PromptCallback = Box<dyn FnOnce(S) + Send>;
    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    static WAITER: Mutex<Option<PromptCallback>> = Mutex::new(None);

    fn finish_prompt(resolved: S) {
        IN_FLIGHT.store(false, Ordering::Release);
        let cb = WAITER.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(cb) = cb {
            cb(resolved);
        }
    }

    pub fn query_microphone_permission() -> S {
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

    pub fn request_microphone_permission(
        on_complete: Option<PromptCallback>,
    ) -> Result<(), VoiceError> {
        let key = NSString::from_str("NSMicrophoneUsageDescription");
        if NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&key)
            .is_none()
        {
            return Err(VoiceError::MissingMicrophoneUsageDescription);
        }
        if let Some(cb) = on_complete {
            *WAITER.lock().unwrap_or_else(|e| e.into_inner()) = Some(cb);
        }
        if IN_FLIGHT.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let Some(dev) = AnyClass::get(c"AVCaptureDevice") else {
            finish_prompt(S::Denied);
            return Err(VoiceError::MicrophonePermissionDenied);
        };
        let done =
            RcBlock::new(|g: Bool| finish_prompt(if g.as_bool() { S::Granted } else { S::Denied }));
        // SAFETY: AVCaptureDevice class method; AVFoundation copies block until completion.
        let _: () = unsafe {
            objc2::msg_send![
                dev,
                requestAccessForMediaType: AVMediaTypeAudio,
                completionHandler: &*done
            ]
        };
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub use platform::{query_microphone_permission, request_microphone_permission};

#[cfg(not(target_os = "macos"))]
pub fn query_microphone_permission() -> S {
    S::SystemManaged
}

#[cfg(not(target_os = "macos"))]
pub fn request_microphone_permission(
    on_complete: Option<Box<dyn FnOnce(S) + Send>>,
) -> Result<(), VoiceError> {
    if let Some(cb) = on_complete {
        cb(S::SystemManaged);
    }
    Ok(())
}
