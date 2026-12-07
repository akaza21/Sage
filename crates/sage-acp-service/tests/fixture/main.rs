mod child;
mod coverage;
#[cfg(windows)]
mod external_delivery_tests;
#[cfg(windows)]
mod external_fixture_adapters;
#[cfg(windows)]
mod external_fixture_runtime;
#[cfg(windows)]
mod external_fixture_support;
#[cfg(windows)]
mod external_tests;
mod frozen_tests;
mod host;
mod ledger_limit_tests;
mod oracle;
#[cfg(windows)]
mod resume_external_tests;
mod test_support;
#[cfg(windows)]
mod windows_literal_tests;

mod adapter {
    pub(crate) use sage_test_fixtures::FixtureAdapter;
}
mod generated_cases {
    pub(crate) use sage_test_fixtures::{FROZEN_CASES, FrozenCase, FrozenOwner, FrozenPhase};
}
mod wire {
    pub(crate) use sage_test_fixtures::capture_steps;
}
