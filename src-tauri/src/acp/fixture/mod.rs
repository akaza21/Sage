#![cfg(feature = "acp-fixture")]

#[cfg(all(test, windows))]
mod characterization_external_tests;
#[cfg(test)]
mod child;
#[cfg(test)]
mod codex_menu_tests;
#[cfg(test)]
mod coverage;
#[cfg(all(test, windows))]
mod external_delivery_tests;
#[cfg(all(test, windows))]
mod external_fixture_adapters;
#[cfg(all(test, windows))]
mod external_fixture_runtime;
#[cfg(all(test, windows))]
mod external_fixture_support;
#[cfg(all(test, windows))]
mod external_tests;
#[cfg(test)]
mod frozen_tests;
#[cfg(test)]
mod host;
#[cfg(test)]
mod ledger_limit_tests;
#[cfg(test)]
mod oracle;
#[cfg(all(test, windows))]
mod resume_external_tests;
#[cfg(test)]
mod test_support;
#[cfg(all(test, windows))]
mod windows_literal_tests;
#[cfg(test)]
mod wire_acp_resource_tests;
#[cfg(test)]
mod wire_native_projection_tests;
#[cfg(test)]
mod wire_parity_tests;
#[cfg(test)]
mod wire_pi_activation_tests;

#[cfg(test)]
mod adapter {
    pub(crate) use sage_test_fixtures::FixtureAdapter;
}
#[cfg(test)]
mod generated_cases {
    pub(crate) use sage_test_fixtures::{FROZEN_CASES, FrozenCase, FrozenOwner, FrozenPhase};
}
#[cfg(test)]
mod wire {
    pub(crate) use sage_test_fixtures::capture_steps;
}

#[cfg(windows)]
pub(crate) use sage_test_fixtures::FixtureAdapter;
#[cfg(any(test, all(windows, debug_assertions)))]
pub(crate) use sage_test_fixtures::native_case_discovery_reply;
#[cfg(test)]
pub(crate) use sage_test_fixtures::{
    child_opened_wire_for_test, claude_sdk_wire_for_test, codex_user_input_wire_for_test,
    pi_journey_steps_for_test, replay_native, run_pi_step_for_test, title_wire,
};
