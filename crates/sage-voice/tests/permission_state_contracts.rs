//! Black-box contract tests for `sage-voice`'s microphone permission status mapping,
//! OS-specific guidance, and capture preflight decision seam.
//!
//! Contracts locked in:
//! 1. macOS `AVAuthorizationStatus` (`0..=3`) maps cleanly to `MicrophonePermissionStatus`, and
//!    `SystemManaged` provides truthful neutral OS guidance on Windows/Linux (never "Allowed").
//! 2. `preflight_microphone_permission` admits `Granted` and `SystemManaged`, refuses `Denied`,
//!    `Restricted`, and `Prompting` with zero prompt calls, and triggers one prompt on `Unknown`.

use std::cell::Cell;

use sage_voice::{MicrophonePermissionStatus as S, VoiceError, preflight_microphone_permission};

#[test]
fn permission_status_mapping_guidance_and_preflight_contracts() {
    let cases = [
        (
            0,
            S::Unknown,
            "Not requested",
            "macos",
            Some("not been granted"),
        ),
        (
            1,
            S::Restricted,
            "Restricted",
            "macos",
            Some("system policy"),
        ),
        (
            2,
            S::Denied,
            "Blocked",
            "macos",
            Some("System Settings -> Privacy & Security -> Microphone"),
        ),
        (
            2,
            S::Denied,
            "Blocked",
            "windows",
            Some("Settings > Privacy & security > Microphone"),
        ),
        (3, S::Granted, "Allowed", "macos", None),
        (
            99,
            S::Unknown,
            "Not requested",
            "linux",
            Some("not been granted"),
        ),
    ];
    for (raw, want, label, os, needle) in cases {
        let status = S::from_macos_auth_status(raw);
        assert_eq!((status, status.badge_label()), (want, label));
        let msg = status.actionable_message_for_os(os);
        assert_eq!(msg.is_some(), needle.is_some());
        if let (Some(m), Some(n)) = (msg, needle) {
            assert!(m.contains(n), "expected {n:?} in {m:?}");
        }
    }

    assert_eq!(S::SystemManaged.badge_label(), "Managed by OS");
    assert!(
        S::SystemManaged
            .actionable_message_for_os("windows")
            .is_some_and(|m| m.contains("Settings > Privacy & security > Microphone"))
    );
    assert!(
        S::SystemManaged
            .actionable_message_for_os("linux")
            .is_some_and(|m| m.contains("managed by your OS"))
    );

    let prompts = Cell::new(0usize);
    let bump = || {
        prompts.set(prompts.get() + 1);
        Ok(())
    };
    assert!(preflight_microphone_permission(S::Granted, bump).is_ok());
    assert!(preflight_microphone_permission(S::SystemManaged, bump).is_ok());
    assert!(matches!(
        preflight_microphone_permission(S::Denied, bump),
        Err(VoiceError::MicrophonePermissionDenied)
    ));
    assert!(matches!(
        preflight_microphone_permission(S::Restricted, bump),
        Err(VoiceError::MicrophonePermissionRestricted)
    ));
    assert!(matches!(
        preflight_microphone_permission(S::Prompting, bump),
        Err(VoiceError::MicrophonePermissionPrompting)
    ));
    assert_eq!(prompts.get(), 0);
    assert!(matches!(
        preflight_microphone_permission(S::Unknown, bump),
        Err(VoiceError::MicrophonePermissionPrompting)
    ));
    assert_eq!(prompts.get(), 1);
}
