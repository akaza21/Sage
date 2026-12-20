//! Black-box contract tests for `sage-voice`'s microphone permission state machine,
//! macOS `AVAuthorizationStatus` mapping, and capture handle release guarantees.
//!
//! Contracts locked in:
//! 1. macOS `AVAuthorizationStatus` (`0..=3`) maps to `MicrophonePermissionStatus` with
//!    platform-specific recovery guidance (`System Settings -> Privacy & Security -> Microphone`).
//! 2. `Denied`, `Restricted`, and `Prompting` refuse capture without opening an audio stream or
//!    duplicating OS prompts; `Unknown` triggers a single non-blocking prompt.
//! 3. `Granted` opens capture, repeat start replaces cleanly, stop/drop releases immediately, and
//!    repeat stop is an idempotent no-op with zero leaked handles.

use std::cell::Cell;
use std::rc::Rc;

use sage_voice::{MicrophonePermissionMachine, MicrophonePermissionStatus as S, VoiceError};

struct TrackedHandle(Rc<Cell<usize>>);
impl Drop for TrackedHandle {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn permission_status_mapping_and_state_machine_capture_release_contracts() {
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

    let (mut machine, mut active) = (MicrophonePermissionMachine::default(), None);
    let (prompts, opens, releases) = (Cell::new(0), Cell::new(0), Rc::new(Cell::new(0)));
    let run = |m: &mut MicrophonePermissionMachine, slot: &mut Option<TrackedHandle>, os: S| {
        m.start_guarded(
            slot,
            os,
            || {
                prompts.set(prompts.get() + 1);
                Ok(())
            },
            || {
                opens.set(opens.get() + 1);
                Ok(TrackedHandle(Rc::clone(&releases)))
            },
        )
    };

    assert!(matches!(
        run(&mut machine, &mut active, S::Denied),
        Err(VoiceError::MicrophonePermissionDenied)
    ));
    assert!(matches!(
        run(&mut machine, &mut active, S::Restricted),
        Err(VoiceError::MicrophonePermissionRestricted)
    ));
    assert_eq!((prompts.get(), opens.get(), active.is_none()), (0, 0, true));

    assert!(matches!(
        run(&mut machine, &mut active, S::Unknown),
        Err(VoiceError::MicrophonePermissionPrompting)
    ));
    assert_eq!(machine.status(), S::Prompting);
    assert!(matches!(
        run(&mut machine, &mut active, S::Unknown),
        Err(VoiceError::MicrophonePermissionPrompting)
    ));
    assert_eq!((prompts.get(), opens.get(), active.is_none()), (1, 0, true));

    assert_eq!(machine.complete_prompt(false), S::Denied);
    assert_eq!(machine.complete_prompt(true), S::Granted);

    run(&mut machine, &mut active, S::Granted).unwrap();
    assert_eq!(
        (opens.get(), releases.get(), active.is_some()),
        (1, 0, true)
    );
    run(&mut machine, &mut active, S::Granted).unwrap();
    assert_eq!(
        (opens.get(), releases.get(), active.is_some()),
        (2, 1, true)
    );
    assert!(active.take().is_some());
    assert!(active.take().is_none());
    assert_eq!((releases.get(), active.is_none()), (2, true));

    {
        let mut scoped = None;
        run(&mut machine, &mut scoped, S::Granted).unwrap();
        assert_eq!(releases.get(), 2);
    }
    assert_eq!((opens.get(), releases.get()), (3, 3));
}
