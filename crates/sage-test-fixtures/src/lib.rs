#[cfg(feature = "fixture")]
mod fixture;
#[cfg(feature = "fixture")]
pub use fixture::{
    FROZEN_CASES, FixtureAdapter, FixtureError, FrozenCase, FrozenOwner, FrozenPhase, WireState,
    capture_steps, child_opened_wire_for_test, claude_sdk_wire_for_test,
    codex_user_input_wire_for_test, execute_with_io, is_native_replay_case,
    native_case_discovery_reply, pi_journey_steps_for_test, replay_native, replay_native_before,
    run, run_pi_step_for_test, title_wire,
};
