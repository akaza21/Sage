mod adapter;
mod cases;
mod discovery;
mod generated_cases;
mod interpreter;
mod process_ops;
mod step_spec;
mod wire;
mod wire_payload;

use std::ffi::OsString;

use self::cases::FixtureInvocation;

pub use adapter::FixtureAdapter;
pub use discovery::native_case_discovery_reply;
pub use generated_cases::{FROZEN_CASES, FrozenCase, FrozenOwner, FrozenPhase};
pub use wire::{
    WireState, capture_steps, child_opened_wire_for_test, claude_sdk_wire_for_test,
    codex_user_input_wire_for_test, execute_with_io, pi_journey_steps_for_test, replay_native,
    replay_native_before, run_pi_step_for_test, title_wire,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureError {
    DeferredCase,
    ExpandedLimit,
    HostOracleRequired,
    InstructionLimit,
    InvalidArguments,
    Io,
    UnknownStep,
}

pub fn is_native_replay_case(case: &str) -> bool {
    sage_acp_protocol::native_cases::JOURNEY_CASES
        .iter()
        .any(|entry| entry.id == case)
}

pub fn run(arguments: impl IntoIterator<Item = OsString>) -> Result<i32, FixtureError> {
    interpreter::execute(FixtureInvocation::parse(arguments)?)
}

#[cfg(test)]
mod tests;
